package auth

import (
	"context"
	"crypto/rand"
	"crypto/rsa"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"slices"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-jose/go-jose/v4"
)

const testIssuer = "https://keycloak.example/auth/realms/master"

// realm is a fake Keycloak: a JWKS endpoint that can rotate keys or fail, and signers for its keys.
type realm struct {
	t       *testing.T
	srv     *httptest.Server
	mu      sync.Mutex
	public  []jose.JSONWebKey
	signers map[string]jose.Signer
	down    bool
	fetches atomic.Int32
}

func newRealm(t *testing.T) *realm {
	r := &realm{t: t, signers: map[string]jose.Signer{}}
	r.srv = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		r.fetches.Add(1)
		r.mu.Lock()
		defer r.mu.Unlock()
		if r.down {
			http.Error(w, "keycloak is restarting", http.StatusServiceUnavailable)
			return
		}
		_ = json.NewEncoder(w).Encode(jose.JSONWebKeySet{Keys: r.public})
	}))
	t.Cleanup(r.srv.Close)
	r.addKey("k1")
	return r
}

// addKey publishes a new signing key (and an encryption key next to it, as Keycloak does).
func (r *realm) addKey(kid string) {
	key, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		r.t.Fatal(err)
	}
	signer, err := jose.NewSigner(jose.SigningKey{Algorithm: jose.RS256, Key: jose.JSONWebKey{Key: key, KeyID: kid}}, nil)
	if err != nil {
		r.t.Fatal(err)
	}
	enc, _ := rsa.GenerateKey(rand.Reader, 2048)
	r.mu.Lock()
	defer r.mu.Unlock()
	r.public = append(r.public,
		jose.JSONWebKey{Key: &key.PublicKey, KeyID: kid, Algorithm: "RS256", Use: "sig"},
		jose.JSONWebKey{Key: &enc.PublicKey, KeyID: kid + "-enc", Algorithm: "RSA-OAEP", Use: "enc"},
	)
	r.signers[kid] = signer
}

func (r *realm) removeKey(kid string) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.public = slices.DeleteFunc(r.public, func(k jose.JSONWebKey) bool { return k.KeyID == kid })
}

func (r *realm) setDown(down bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.down = down
}

func (r *realm) sign(kid string, claims map[string]any) string {
	r.mu.Lock()
	signer, ok := r.signers[kid]
	r.mu.Unlock()
	if !ok {
		// A key the realm never published: a forgery with a made-up kid.
		key, _ := rsa.GenerateKey(rand.Reader, 2048)
		signer, _ = jose.NewSigner(jose.SigningKey{Algorithm: jose.RS256, Key: jose.JSONWebKey{Key: key, KeyID: kid}}, nil)
	}
	b, _ := json.Marshal(claims)
	obj, err := signer.Sign(b)
	if err != nil {
		r.t.Fatal(err)
	}
	s, _ := obj.CompactSerialize()
	return s
}

func baseClaims() map[string]any {
	return map[string]any{
		"iss": testIssuer, "aud": []string{"hvatit", "account"}, "azp": "hvatit", "sub": "user-1", "typ": "Bearer",
		"exp": time.Now().Add(time.Hour).Unix(), "iat": time.Now().Unix(),
		"name": "Павел Иванов", "preferred_username": "pavel", "email": "p@example.org",
		"realm_access": map[string]any{"roles": []string{"hvatit", "default-roles-master"}},
	}
}

func TestCheck(t *testing.T) {
	r := newRealm(t)
	// The issuer is configured with a trailing slash the provider's tokens do not have: they still pass, and
	// the app is told the issuer exactly as configured.
	c := New(context.Background(), testIssuer+"/", "hvatit", r.srv.URL)
	if cfg := c.Config(); !cfg.Enabled || cfg.Issuer != testIssuer+"/" || cfg.ClientID != "hvatit" ||
		!slices.Equal(cfg.Scopes, []string{"openid", "profile", "email", "offline_access"}) {
		t.Fatalf("config %+v", cfg)
	}

	cl, err := c.Check(context.Background(), r.sign("k1", baseClaims()))
	if err != nil {
		t.Fatalf("a good token: %v", err)
	}
	if cl.Subject != "user-1" || cl.Username != "pavel" || cl.Name != "Павел Иванов" || cl.Email != "p@example.org" {
		t.Fatalf("claims %+v", cl)
	}
	if !cl.HasRole("hvatit") || cl.HasRole("hvatit-admin") || cl.HasRole("") {
		t.Fatalf("roles %v", cl.Roles)
	}
	if time.Until(cl.Expiry) < 59*time.Minute {
		t.Fatalf("expiry %v", cl.Expiry)
	}
	if since := time.Since(cl.IssuedAt); since < 0 || since > 2*time.Second {
		t.Fatalf("issued at %v", cl.IssuedAt)
	}

	// No role is required: Keycloak only proves who it is, the backend decides on access.
	m := baseClaims()
	delete(m, "realm_access")
	if cl, err := c.Check(context.Background(), r.sign("k1", m)); err != nil || len(cl.Roles) != 0 {
		t.Fatalf("a token without roles must pass: %+v %v", cl, err)
	}
	// iat is not required either: without it IssuedAt stays zero.
	m = baseClaims()
	delete(m, "iat")
	if cl, err := c.Check(context.Background(), r.sign("k1", m)); err != nil || !cl.IssuedAt.IsZero() {
		t.Fatalf("a token without iat: %+v %v", cl, err)
	}

	invalid := map[string]func(m map[string]any){
		"other client":  func(m map[string]any) { m["azp"] = "grafana" },
		"no azp":        func(m map[string]any) { delete(m, "azp") },
		"other aud":     func(m map[string]any) { m["aud"] = "grafana" },
		"other issuer":  func(m map[string]any) { m["iss"] = "https://evil/realms/master" },
		"id token":      func(m map[string]any) { m["typ"] = "ID" },
		"refresh token": func(m map[string]any) { m["typ"] = "Refresh" },
		"no subject":    func(m map[string]any) { delete(m, "sub") },
	}
	for name, mod := range invalid {
		m := baseClaims()
		mod(m)
		if _, err := c.Check(context.Background(), r.sign("k1", m)); !errors.Is(err, ErrInvalid) {
			t.Errorf("%s: want ErrInvalid, got %v", name, err)
		}
	}
	m = baseClaims()
	m["exp"] = time.Now().Add(-time.Minute).Unix()
	if _, err := c.Check(context.Background(), r.sign("k1", m)); !errors.Is(err, ErrExpired) {
		t.Errorf("expired: want ErrExpired, got %v", err)
	}
	if _, err := c.Check(context.Background(), "   "); !errors.Is(err, ErrNoToken) {
		t.Errorf("empty: %v", err)
	}
	if _, err := c.Check(context.Background(), "not.a.jwt"); !errors.Is(err, ErrInvalid) {
		t.Errorf("garbage: %v", err)
	}
	// A token signed with a key the realm never had.
	if _, err := c.Check(context.Background(), r.sign("evil", baseClaims())); !errors.Is(err, ErrInvalid) {
		t.Errorf("foreign key: %v", err)
	}
}

// A Keycloak that cannot be reached must read as "try later", never as "sign in again": otherwise every
// phone is signed out when the API starts before Keycloak (a cluster reboot).
func TestCheckKeycloakDown(t *testing.T) {
	r := newRealm(t)
	c := New(context.Background(), testIssuer, "hvatit", r.srv.URL)
	now := time.Now()
	c.keys.now = func() time.Time { return now }

	r.setDown(true)
	if _, err := c.Check(context.Background(), r.sign("k1", baseClaims())); !errors.Is(err, ErrUnavailable) {
		t.Fatalf("cold start, Keycloak down: want ErrUnavailable, got %v", err)
	}
	// Within the refetch floor the answer stays "unavailable" without asking Keycloak again.
	before := r.fetches.Load()
	if _, err := c.Check(context.Background(), r.sign("k1", baseClaims())); !errors.Is(err, ErrUnavailable) {
		t.Fatalf("second call while down: %v", err)
	}
	if r.fetches.Load() != before {
		t.Fatalf("refetched within %v", keysMinInterval)
	}

	r.setDown(false)
	now = now.Add(keysMinInterval)
	if _, err := c.Check(context.Background(), r.sign("k1", baseClaims())); err != nil {
		t.Fatalf("Keycloak is back: %v", err)
	}

	// Keys we hold keep working while Keycloak is down, even after they are due for a refresh.
	r.setDown(true)
	now = now.Add(keysMaxAge + time.Minute)
	for i := 0; i < 3; i++ {
		if _, err := c.Check(context.Background(), r.sign("k1", baseClaims())); err != nil {
			t.Fatalf("cached key with Keycloak down (call %d): %v", i, err)
		}
	}
}

func TestCheckKeyRotationAndForgeries(t *testing.T) {
	r := newRealm(t)
	c := New(context.Background(), testIssuer, "hvatit", r.srv.URL)
	now := time.Now()
	c.keys.now = func() time.Time { return now }

	if _, err := c.Check(context.Background(), r.sign("k1", baseClaims())); err != nil {
		t.Fatal(err)
	}
	if n := r.fetches.Load(); n != 1 {
		t.Fatalf("one fetch for the first token, got %d", n)
	}
	// Valid tokens of a known key never touch Keycloak.
	for i := 0; i < 5; i++ {
		if _, err := c.Check(context.Background(), r.sign("k1", baseClaims())); err != nil {
			t.Fatal(err)
		}
	}
	if n := r.fetches.Load(); n != 1 {
		t.Fatalf("cached keys refetched: %d fetches", n)
	}

	// Forged tokens with made-up key ids: one refetch per interval at most, all refused as invalid.
	now = now.Add(keysMinInterval)
	for i := 0; i < 20; i++ {
		if _, err := c.Check(context.Background(), r.sign("made-up", baseClaims())); !errors.Is(err, ErrInvalid) {
			t.Fatalf("forgery %d: %v", i, err)
		}
	}
	if n := r.fetches.Load(); n != 2 {
		t.Fatalf("20 forgeries caused %d fetches, want 1 more", n-1)
	}

	// The realm rotates: a token with the new key id makes one refetch and passes.
	r.addKey("k2")
	now = now.Add(keysMinInterval)
	if _, err := c.Check(context.Background(), r.sign("k2", baseClaims())); err != nil {
		t.Fatalf("token of the new key: %v", err)
	}

	// The old key is removed: after the keys are due, a refresh in the background drops it.
	r.removeKey("k1")
	now = now.Add(keysMaxAge)
	if _, err := c.Check(context.Background(), r.sign("k1", baseClaims())); err != nil {
		t.Fatalf("the due refresh happens in the background, this call still passes: %v", err)
	}
	deadline := time.Now().Add(5 * time.Second)
	for {
		c.keys.mu.Lock()
		gone := !hasKid(c.keys.keys, "k1")
		c.keys.mu.Unlock()
		if gone {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("the background refresh never dropped the removed key")
		}
		time.Sleep(10 * time.Millisecond)
	}
	if _, err := c.Check(context.Background(), r.sign("k1", baseClaims())); !errors.Is(err, ErrInvalid) {
		t.Fatalf("a removed key must stop working: %v", err)
	}
	if _, err := c.Check(context.Background(), r.sign("k2", baseClaims())); err != nil {
		t.Fatalf("the current key: %v", err)
	}
}

// Many first calls at once (the app opens several streams after sign-in) make one JWKS request.
func TestCheckSingleFetch(t *testing.T) {
	r := newRealm(t)
	c := New(context.Background(), testIssuer, "hvatit", r.srv.URL)
	tok := r.sign("k1", baseClaims())
	var wg sync.WaitGroup
	errs := make(chan error, 16)
	for i := 0; i < 16; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			_, err := c.Check(context.Background(), tok)
			errs <- err
		}()
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		if err != nil {
			t.Fatal(err)
		}
	}
	if n := r.fetches.Load(); n != 1 {
		t.Fatalf("16 concurrent first calls made %d fetches", n)
	}
}

// email_verified travels with the claims: the administrators' notice tells a checked address from one the
// person merely typed. A token without the claim counts as unchecked.
func TestCheckEmailVerified(t *testing.T) {
	r := newRealm(t)
	c := New(context.Background(), testIssuer, "hvatit", r.srv.URL)
	for _, tc := range []struct {
		claim any
		want  bool
	}{{true, true}, {false, false}, {nil, false}} {
		claims := baseClaims()
		if tc.claim != nil {
			claims["email_verified"] = tc.claim
		}
		cl, err := c.Check(context.Background(), r.sign("k1", claims))
		if err != nil || cl.EmailVerified != tc.want {
			t.Fatalf("email_verified %v: %+v %v", tc.claim, cl, err)
		}
	}
}
