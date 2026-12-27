package auth

import (
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-jose/go-jose/v4"
)

// provider is a fake OpenID Connect provider of another make than Keycloak: a discovery document at
// <issuer>/.well-known/openid-configuration that names its JWKS, and an ES256 signer.
type provider struct {
	t         *testing.T
	srv       *httptest.Server
	issuer    string // set by newProvider from the server's URL and the path
	docIssuer string // what the discovery document claims; "" = issuer
	signer    jose.Signer
	key       *ecdsa.PrivateKey
	discovery atomic.Int32
	jwks      atomic.Int32
}

// newProvider serves a provider whose issuer is the server's URL + path (Authentik: "/application/o/<slug>/",
// with the slash; Zitadel: "").
func newProvider(t *testing.T, path string) *provider {
	t.Helper()
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	p := &provider{t: t, key: key}
	jwk := jose.JSONWebKey{Key: &key.PublicKey, KeyID: "es-1", Algorithm: "ES256", Use: "sig"}
	mux := http.NewServeMux()
	mux.HandleFunc("GET "+strings.TrimSuffix(path, "/")+"/.well-known/openid-configuration", func(w http.ResponseWriter, _ *http.Request) {
		p.discovery.Add(1)
		iss := p.docIssuer
		if iss == "" {
			iss = p.issuer
		}
		_ = json.NewEncoder(w).Encode(map[string]any{
			"issuer": iss, "jwks_uri": p.srv.URL + "/keys", "authorization_endpoint": p.srv.URL + "/authorize",
		})
	})
	mux.HandleFunc("GET /keys", func(w http.ResponseWriter, _ *http.Request) {
		p.jwks.Add(1)
		_ = json.NewEncoder(w).Encode(jose.JSONWebKeySet{Keys: []jose.JSONWebKey{jwk}})
	})
	p.srv = httptest.NewServer(mux)
	t.Cleanup(p.srv.Close)
	p.issuer = p.srv.URL + path
	p.signer, err = jose.NewSigner(jose.SigningKey{Algorithm: jose.ES256, Key: jose.JSONWebKey{Key: key, KeyID: "es-1"}},
		(&jose.SignerOptions{}).WithType("at+jwt"))
	if err != nil {
		t.Fatal(err)
	}
	return p
}

func (p *provider) sign(claims map[string]any) string {
	p.t.Helper()
	b, _ := json.Marshal(claims)
	obj, err := p.signer.Sign(b)
	if err != nil {
		p.t.Fatal(err)
	}
	s, _ := obj.CompactSerialize()
	return s
}

// signTyped signs with the JOSE header typ given ("" = none).
func (p *provider) signTyped(claims map[string]any, typ string) string {
	p.t.Helper()
	opts := &jose.SignerOptions{}
	if typ != "" {
		opts = opts.WithType(jose.ContentType(typ))
	}
	signer, err := jose.NewSigner(jose.SigningKey{Algorithm: jose.ES256, Key: jose.JSONWebKey{Key: p.key, KeyID: "es-1"}}, opts)
	if err != nil {
		p.t.Fatal(err)
	}
	b, _ := json.Marshal(claims)
	obj, err := signer.Sign(b)
	if err != nil {
		p.t.Fatal(err)
	}
	s, _ := obj.CompactSerialize()
	return s
}

// authentikClaims are an access token of Authentik's OAuth2 provider: the issuer ends with a slash, aud is
// a plain string, the groups are the roles.
func authentikClaims(issuer string) map[string]any {
	return map[string]any{
		"iss": issuer, "sub": "4f1c5c2b9e", "aud": "hvatit", "azp": "hvatit", "exp": time.Now().Add(time.Hour).Unix(),
		"iat": time.Now().Unix(), "auth_time": time.Now().Unix(), "acr": "goauthentik.io/providers/oauth2/default",
		"uid": "kX9p", "email": "anna@example.org", "email_verified": true, "name": "Анна Петрова",
		"given_name": "Анна", "preferred_username": "anna", "nickname": "anna", "groups": []any{"hvatit", "hvatit-admin", "staff"},
	}
}

// zitadelClaims are a JWT access token of Zitadel: aud holds the client and the project, the client is in
// client_id (RFC 9068) and there is no azp, the roles are an object keyed by role.
func zitadelClaims(issuer string) map[string]any {
	return map[string]any{
		"iss": issuer, "sub": "282743618273", "aud": []any{"282743@hvatit", "282741"}, "client_id": "282743@hvatit",
		"exp": time.Now().Add(time.Hour).Unix(), "iat": time.Now().Unix(), "nbf": time.Now().Unix(), "jti": "2827436",
		"urn:zitadel:iam:org:project:roles": map[string]any{
			"hvatit-admin": map[string]any{"282740": "org.example.org"},
			"hvatit":       map[string]any{"282740": "org.example.org"},
		},
		"email": "boris@example.org", "name": "Борис", "preferred_username": "boris@example.org",
	}
}

func TestAuthentikStyleProvider(t *testing.T) {
	p := newProvider(t, "/application/o/hvatit/")
	c := NewChecker(Options{Issuer: p.issuer, ClientID: "hvatit", RolesClaim: "groups", RequireAZP: true})
	if c.Config().Issuer != p.issuer || !strings.HasSuffix(c.Config().Issuer, "/") {
		t.Fatalf("the issuer goes to the app exactly as configured: %q", c.Config().Issuer)
	}
	cl, err := c.Check(context.Background(), p.sign(authentikClaims(p.issuer)))
	if err != nil {
		t.Fatalf("an Authentik token: %v", err)
	}
	if cl.Subject != "4f1c5c2b9e" || cl.Username != "anna" || cl.Name != "Анна Петрова" || !cl.EmailVerified ||
		!slices.Equal(cl.Roles, []string{"hvatit", "hvatit-admin", "staff"}) || !cl.HasRole("hvatit-admin") {
		t.Fatalf("claims %+v", cl)
	}
	// The keys came from the discovery document, which was read once.
	for range 3 {
		if _, err := c.Check(context.Background(), p.sign(authentikClaims(p.issuer))); err != nil {
			t.Fatal(err)
		}
	}
	if p.discovery.Load() != 1 || p.jwks.Load() != 1 {
		t.Fatalf("discovery %d, jwks %d: want one of each", p.discovery.Load(), p.jwks.Load())
	}

	for name, mod := range map[string]func(m map[string]any){
		"another client's token": func(m map[string]any) { m["azp"] = "grafana"; m["aud"] = []any{"hvatit", "grafana"} },
		"another audience":       func(m map[string]any) { m["aud"] = "grafana" },
		"another provider":       func(m map[string]any) { m["iss"] = "https://auth.example.org/application/o/other/" },
		"an id token":            func(m map[string]any) { m["typ"] = "ID" },
	} {
		m := authentikClaims(p.issuer)
		mod(m)
		if _, err := c.Check(context.Background(), p.sign(m)); !errors.Is(err, ErrInvalid) {
			t.Errorf("%s: want ErrInvalid, got %v", name, err)
		}
	}
	// A configuration without the provider's trailing slash still accepts its tokens.
	c2 := NewChecker(Options{Issuer: strings.TrimSuffix(p.issuer, "/"), ClientID: "hvatit", RolesClaim: "groups", RequireAZP: true})
	if _, err := c2.Check(context.Background(), p.sign(authentikClaims(p.issuer))); err != nil {
		t.Fatalf("issuer without the slash: %v", err)
	}
}

func TestZitadelStyleProvider(t *testing.T) {
	p := newProvider(t, "")
	opts := Options{
		Issuer: p.issuer, ClientID: "282743@hvatit", Audience: "282741", RolesClaim: "urn:zitadel:iam:org:project:roles",
		RequireAZP: true, Scopes: []string{"openid", "profile", "email", "offline_access", "urn:zitadel:iam:org:project:id:282741:aud"},
	}
	c := NewChecker(opts)
	if !slices.Equal(c.Config().Scopes, opts.Scopes) {
		t.Fatalf("scopes %v", c.Config().Scopes)
	}
	cl, err := c.Check(context.Background(), p.sign(zitadelClaims(p.issuer)))
	if err != nil {
		t.Fatalf("a Zitadel token: %v", err)
	}
	if cl.Subject != "282743618273" || !slices.Equal(cl.Roles, []string{"hvatit", "hvatit-admin"}) || cl.EmailVerified {
		t.Fatalf("claims %+v (roles are the keys of the object, sorted)", cl)
	}

	m := zitadelClaims(p.issuer)
	m["client_id"] = "999@other"
	if _, err := c.Check(context.Background(), p.sign(m)); !errors.Is(err, ErrInvalid) {
		t.Fatalf("a token of another client (client_id): %v", err)
	}
	m = zitadelClaims(p.issuer)
	delete(m, "client_id")
	if _, err := c.Check(context.Background(), p.sign(m)); !errors.Is(err, ErrInvalid) {
		t.Fatalf("no client named, OIDC_REQUIRE_AZP on: %v", err)
	}
	// OIDC_REQUIRE_AZP=false: a token that names no client passes on its audience alone; one that names
	// another client still does not.
	opts.RequireAZP = false
	lax := NewChecker(opts)
	if _, err := lax.Check(context.Background(), p.sign(m)); err != nil {
		t.Fatalf("no client named, OIDC_REQUIRE_AZP off: %v", err)
	}
	m["azp"] = "999@other"
	if _, err := lax.Check(context.Background(), p.sign(m)); !errors.Is(err, ErrInvalid) {
		t.Fatalf("another client, OIDC_REQUIRE_AZP off: %v", err)
	}
	m = zitadelClaims(p.issuer)
	m["aud"] = []any{"282743@hvatit"}
	if _, err := c.Check(context.Background(), p.sign(m)); !errors.Is(err, ErrInvalid) {
		t.Fatalf("the project is not in the audience: %v", err)
	}
}

// A discovery document of another issuer is a misconfiguration (or worse): no key is trusted, and the call
// is told to retry later rather than to sign in again.
func TestDiscoveryOfAnotherIssuer(t *testing.T) {
	p := newProvider(t, "")
	p.docIssuer = "https://evil.example.org"
	c := NewChecker(Options{Issuer: p.issuer, ClientID: "282743@hvatit", Audience: "282741", RequireAZP: true})
	if _, err := c.Check(context.Background(), p.sign(zitadelClaims(p.issuer))); !errors.Is(err, ErrUnavailable) {
		t.Fatalf("want ErrUnavailable, got %v", err)
	}
	if p.jwks.Load() != 0 {
		t.Fatal("the keys of an issuer that is not ours were fetched")
	}
}

func TestRolesAt(t *testing.T) {
	claims := map[string]any{
		"realm_access":              map[string]any{"roles": []any{"hvatit", "default-roles", 7, "", "hvatit"}},
		"https://example.org/roles": []any{"admin"},
		"role":                      "editor",
		"nested":                    map[string]any{"deeper": map[string]any{"roles": map[string]any{"b": true, "a": 1}}},
		"scalar":                    42.0,
	}
	for path, want := range map[string][]string{
		"realm_access.roles":        {"hvatit", "default-roles"}, // non-strings, blanks and repeats dropped
		"https://example.org/roles": {"admin"},                   // a namespaced claim is found by its whole name
		"role":                      {"editor"},
		"nested.deeper.roles":       {"a", "b"},
		"scalar":                    nil,
		"realm_access.roles.extra":  nil,
		"missing":                   nil,
		"role.sub":                  nil,
	} {
		if got := RolesAt(claims, path); !slices.Equal(got, want) {
			t.Errorf("RolesAt(%q) = %v, want %v", path, got, want)
		}
	}
}

// Security regression (minor): the checker accepted the ID tokens of providers that do not mark the type in a
// claim (Authentik, Zitadel): they carry the client as aud and azp like an access token. An ID token is told
// by the hashes only it carries (at_hash, c_hash, s_hash); a JWT of another kind by its JOSE header typ. A
// nonce is no sign: Keycloak and Authentik put it into access tokens too.
func TestIDTokensAndOtherJWTsAreRefused(t *testing.T) {
	p := newProvider(t, "/application/o/hvatit/")
	c := NewChecker(Options{Issuer: p.issuer, ClientID: "hvatit", RolesClaim: "groups", RequireAZP: true})
	ctx := context.Background()

	withNonce := authentikClaims(p.issuer)
	withNonce["nonce"] = "n-0S6_WzA2Mj"
	if _, err := c.Check(ctx, p.sign(withNonce)); err != nil {
		t.Fatalf("an access token with a nonce (as Authentik issues them): %v", err)
	}
	for _, claim := range []string{"at_hash", "c_hash", "s_hash"} {
		id := authentikClaims(p.issuer)
		id["nonce"] = "n-0S6_WzA2Mj"
		id[claim] = "77QmUPtjPfzWtF2AnpK9RQ"
		if _, err := c.Check(ctx, p.sign(id)); !errors.Is(err, ErrInvalid) || !strings.Contains(err.Error(), "ID token") {
			t.Errorf("an ID token with %s: %v", claim, err)
		}
	}
	z := newProvider(t, "")
	zc := NewChecker(Options{Issuer: z.issuer, ClientID: "282743@hvatit", Audience: "282741", RequireAZP: true})
	zid := zitadelClaims(z.issuer)
	zid["at_hash"], zid["azp"] = "x5PmYfUQd2fRkc2qVd8wPQ", "282743@hvatit"
	if _, err := zc.Check(ctx, z.sign(zid)); !errors.Is(err, ErrInvalid) {
		t.Errorf("a Zitadel ID token: %v", err)
	}

	for typ, ok := range map[string]bool{
		"": true, "JWT": true, "jwt": true, "at+jwt": true, "application/at+jwt": true, "application/jwt": true,
		"logout+jwt": false, "dpop+jwt": false, "secevent+jwt": false, "JOSE+JSON": false,
	} {
		_, err := c.Check(ctx, p.signTyped(authentikClaims(p.issuer), typ))
		if ok && err != nil {
			t.Errorf("header typ %q: %v", typ, err)
		}
		if !ok && !errors.Is(err, ErrInvalid) {
			t.Errorf("header typ %q: want ErrInvalid, got %v", typ, err)
		}
	}
}
