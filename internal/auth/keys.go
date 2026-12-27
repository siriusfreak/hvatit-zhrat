package auth

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	neturl "net/url"
	"strings"
	"sync"
	"time"

	"github.com/go-jose/go-jose/v4"
)

// signingAlgs are the JWS algorithms a token may use: Keycloak, Authentik and Zitadel sign with RS256 by
// default; ES256 and PS256 are offered by some of them, EdDSA by Authentik.
var signingAlgs = []jose.SignatureAlgorithm{jose.RS256, jose.ES256, jose.PS256, jose.ES384, jose.RS384, jose.EdDSA}

const (
	// keysMinInterval bounds how often a token whose key is not known makes us read the JWKS again: a flood
	// of forged tokens with made-up key ids costs the provider one request per interval, not one per token.
	keysMinInterval = 10 * time.Second
	// keysMaxAge re-reads the keys of a known token now and then, so a key the realm removed stops working.
	keysMaxAge = time.Hour
	// keysFetchTimeout bounds one JWKS request. The fetch does not use the caller's context: a cancelled
	// call must not cancel the fetch other calls wait for.
	keysFetchTimeout = 10 * time.Second
)

// keySet holds the provider's public signing keys (JWKS) with a cache, one fetch at a time and a floor on
// refetches, and reports "cannot fetch" apart from "bad token". Without a JWKS URL it reads jwks_uri from
// the provider's discovery document once (and again after a failure, under the same floor).
type keySet struct {
	url    string // the JWKS; "" until discovered
	issuer string // for discovery
	client *http.Client
	now    func() time.Time

	mu       sync.Mutex
	keys     []jose.JSONWebKey
	fetched  time.Time // last successful fetch
	tried    time.Time // last attempt, successful or not
	lastErr  error     // of the last attempt
	inflight *keysFetch
}

type keysFetch struct {
	done chan struct{}
	keys []jose.JSONWebKey
	err  error
}

func newKeySet(url, issuer string) *keySet {
	return &keySet{url: url, issuer: issuer, client: &http.Client{Timeout: keysFetchTimeout}, now: time.Now}
}

// verify checks the token's signature and returns its payload. Errors wrap ErrInvalid or ErrUnavailable.
func (k *keySet) verify(ctx context.Context, raw string) ([]byte, error) {
	jws, err := jose.ParseSigned(raw, signingAlgs)
	if err != nil {
		return nil, fmt.Errorf("%w: malformed: %v", ErrInvalid, err)
	}
	if len(jws.Signatures) != 1 {
		return nil, fmt.Errorf("%w: a token must carry exactly one signature", ErrInvalid)
	}
	if typ, ok := jws.Signatures[0].Header.ExtraHeaders[jose.HeaderType]; ok && !accessTokenType(typ) {
		// A JWT of another kind from the same provider (a logout token, a DPoP proof…) is never a login.
		return nil, fmt.Errorf("%w: a token of type %v, not an access token", ErrInvalid, typ)
	}
	kid := jws.Signatures[0].Header.KeyID

	k.mu.Lock()
	keys, fetched, tried, lastErr, running := k.keys, k.fetched, k.tried, k.lastErr, k.inflight != nil
	k.mu.Unlock()
	now := k.now()
	// Joining a fetch that is already running costs the provider nothing; starting one is rate-limited.
	mayFetch := running || tried.IsZero() || now.Sub(tried) >= keysMinInterval

	if payload, ok := verifyWith(jws, keys, kid); ok {
		if now.Sub(fetched) >= keysMaxAge && mayFetch {
			// Known key, old set: read it again in the background, so a key the realm removed stops
			// working, while this call goes on (and an unreachable provider costs it nothing).
			k.start()
		}
		return payload, nil
	}

	// No key we hold verifies the token: a new key (rotation), a forgery, or nothing cached yet.
	if !mayFetch {
		if lastErr != nil && !hasKid(keys, kid) {
			return nil, fmt.Errorf("%w: %v", ErrUnavailable, lastErr)
		}
		return nil, fmt.Errorf("%w: unknown signing key %q", ErrInvalid, kid)
	}
	fresh, err := k.refresh(ctx)
	if err != nil {
		if !hasKid(keys, kid) {
			return nil, fmt.Errorf("%w: %v", ErrUnavailable, err)
		}
		return nil, fmt.Errorf("%w: the signature does not match key %q", ErrInvalid, kid)
	}
	if payload, ok := verifyWith(jws, fresh, kid); ok {
		return payload, nil
	}
	return nil, fmt.Errorf("%w: no key of the realm verifies the token (key %q)", ErrInvalid, kid)
}

// accessTokenType accepts the JOSE header typ of an access token: JWT (what Keycloak, Authentik and Zitadel
// write) or at+jwt (RFC 9068), with or without "application/".
func accessTokenType(typ any) bool {
	s, ok := typ.(string)
	if !ok {
		return false
	}
	s = strings.TrimPrefix(strings.ToLower(strings.TrimSpace(s)), "application/")
	return s == "jwt" || s == "at+jwt"
}

func verifyWith(jws *jose.JSONWebSignature, keys []jose.JSONWebKey, kid string) ([]byte, bool) {
	for i := range keys {
		if kid != "" && keys[i].KeyID != kid {
			continue
		}
		if payload, err := jws.Verify(&keys[i]); err == nil {
			return payload, true
		}
	}
	return nil, false
}

func hasKid(keys []jose.JSONWebKey, kid string) bool {
	if kid == "" {
		return len(keys) > 0
	}
	for _, key := range keys {
		if key.KeyID == kid {
			return true
		}
	}
	return false
}

// start begins a fetch unless one is already running and returns it.
func (k *keySet) start() *keysFetch {
	k.mu.Lock()
	defer k.mu.Unlock()
	if k.inflight == nil {
		k.inflight = &keysFetch{done: make(chan struct{})}
		k.tried = k.now()
		go k.run(k.inflight)
	}
	return k.inflight
}

// refresh reads the JWKS once for everybody waiting at the same time and returns the keys or the error.
// A fetch that finished a moment ago (another call ran it) is not repeated: its result is the answer.
func (k *keySet) refresh(ctx context.Context) ([]jose.JSONWebKey, error) {
	k.mu.Lock()
	if k.inflight == nil && !k.tried.IsZero() && k.now().Sub(k.tried) < keysMinInterval {
		keys, err := k.keys, k.lastErr
		k.mu.Unlock()
		return keys, err
	}
	k.mu.Unlock()
	call := k.start()
	select {
	case <-call.done:
		return call.keys, call.err
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}

func (k *keySet) run(call *keysFetch) {
	keys, err := k.fetch()
	call.keys, call.err = keys, err
	k.mu.Lock()
	if err == nil {
		k.keys, k.fetched = keys, k.now()
	}
	k.lastErr = err
	k.inflight = nil
	k.mu.Unlock()
	close(call.done)
}

// getJSON fetches a small JSON document of the provider.
func (k *keySet) getJSON(ctx context.Context, url, what string, out any) error {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, url, nil)
	if err != nil {
		return fmt.Errorf("%s request: %w", what, err)
	}
	req.Header.Set("Accept", "application/json")
	resp, err := k.client.Do(req)
	if err != nil {
		return fmt.Errorf("get %s: %w", what, err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	if err != nil {
		return fmt.Errorf("read %s: %w", what, err)
	}
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("get %s: %s", what, resp.Status)
	}
	if err := json.Unmarshal(body, out); err != nil {
		return fmt.Errorf("decode %s: %w", what, err)
	}
	return nil
}

// jwksURL is the configured JWKS URL, or the one the discovery document names (OpenID Connect Discovery
// 1.0: <issuer without a trailing slash>/.well-known/openid-configuration, whose issuer must be ours).
func (k *keySet) jwksURL(ctx context.Context) (string, error) {
	k.mu.Lock()
	url := k.url
	k.mu.Unlock()
	if url != "" {
		return url, nil
	}
	var doc struct {
		Issuer  string `json:"issuer"`
		JWKSURI string `json:"jwks_uri"`
	}
	if err := k.getJSON(ctx, strings.TrimSuffix(k.issuer, "/")+"/.well-known/openid-configuration", "discovery document", &doc); err != nil {
		return "", err
	}
	if !sameIssuer(doc.Issuer, k.issuer) {
		return "", fmt.Errorf("the discovery document is of issuer %q, not %q", doc.Issuer, k.issuer)
	}
	if u, err := neturl.Parse(doc.JWKSURI); err != nil || (u.Scheme != "https" && u.Scheme != "http") || u.Host == "" {
		return "", fmt.Errorf("the discovery document names no usable jwks_uri (%q)", doc.JWKSURI)
	}
	k.mu.Lock()
	k.url = doc.JWKSURI
	k.mu.Unlock()
	return doc.JWKSURI, nil
}

// fetch downloads the JWKS and keeps the public signing keys go-jose understands; an encryption key or an
// unknown key type in the set is skipped rather than failing the whole set.
func (k *keySet) fetch() ([]jose.JSONWebKey, error) {
	ctx, cancel := context.WithTimeout(context.Background(), keysFetchTimeout)
	defer cancel()
	url, err := k.jwksURL(ctx)
	if err != nil {
		return nil, err
	}
	var set struct {
		Keys []json.RawMessage `json:"keys"`
	}
	if err := k.getJSON(ctx, url, "jwks", &set); err != nil {
		return nil, err
	}
	var keys []jose.JSONWebKey
	for _, raw := range set.Keys {
		var key jose.JSONWebKey
		if err := key.UnmarshalJSON(raw); err != nil {
			continue
		}
		if (key.Use != "" && key.Use != "sig") || !key.IsPublic() {
			continue
		}
		keys = append(keys, key)
	}
	if len(keys) == 0 {
		return nil, errors.New("the jwks has no public signing keys")
	}
	return keys, nil
}
