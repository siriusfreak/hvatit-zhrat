// Package auth checks the OpenID Connect access tokens of the app (docs/app/ADR-0001-app.md, A5;
// ADR-0002, O3): the app signs in with authorization code + PKCE as a public client, and the server accepts
// a token only from the configured issuer, signed by one of its keys, with the configured audience in aud,
// issued to the app's client (azp, or client_id as RFC 9068 names it) and not expired. The provider only
// proves who the person is: access is decided by the backend's own database (internal/accounts), so no
// role is required here; the roles come back in the claims for the caller to use.
//
// Any provider that issues JWT access tokens works — Keycloak, Authentik, Zitadel… The differences are
// settings (Options): where the roles are (RolesClaim, a dot path: realm_access.roles for Keycloak, groups
// for Authentik, urn:zitadel:iam:org:project:roles for Zitadel, whose value is an object keyed by role),
// the audience, whether azp is required, and the keys, which come from the provider's discovery document
// unless JWKSURL names them.
//
// Adapted from ll's backend/internal/auth, with go-jose underneath instead of go-oidc (whose oauth2
// dependency the module does not carry) and an own key set (keys.go) that tells "the token is bad" from
// "the provider cannot be reached". The first is UNAUTHENTICATED and makes the app sign in again; the second
// must not, or every phone would be signed out whenever the API starts while the provider is still down.
package auth

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"sort"
	"strings"
	"time"

	"github.com/go-jose/go-jose/v4/jwt"
)

// DefaultScopes are what the app asks for: an id, the name and e-mail, and offline_access, so a login lasts
// the provider's offline idle instead of its browser session.
var DefaultScopes = []string{"openid", "profile", "email", "offline_access"}

// DefaultRolesClaim is where Keycloak puts the realm roles.
const DefaultRolesClaim = "realm_access.roles"

// notBeforeLeeway tolerates a provider clock that runs ahead of ours (go-oidc uses the same 5 minutes).
const notBeforeLeeway = 5 * time.Minute

// Claims is what a verified access token says about the person.
type Claims struct {
	Subject  string // the provider's user id (sub)
	Name     string
	Username string // preferred_username
	Email    string
	// EmailVerified: the provider checked the address (email_verified). Without it the name and the e-mail
	// are only what the person typed (an account console, a Google profile name).
	EmailVerified bool
	Roles         []string // from Options.RolesClaim
	// IssuedAt is when the provider issued this access token (iat, whole seconds); zero when the token has
	// none. internal/accounts tells by it the tokens of a session from before the account was deleted.
	IssuedAt time.Time
	Expiry   time.Time
}

// HasRole reports whether the token carries the role; an empty role is never held.
func (c Claims) HasRole(role string) bool {
	return role != "" && slices.Contains(c.Roles, role)
}

// Config is what the app needs to start the login.
type Config struct {
	Enabled  bool
	Issuer   string
	ClientID string
	Scopes   []string
}

// Options configure a Checker.
type Options struct {
	Issuer   string // the provider's issuer, exactly as its tokens and discovery document state it
	ClientID string // the public client of the app
	// Audience must be in the token's aud; "" = ClientID.
	Audience string
	// JWKSURL is where the signing keys are; "" = the jwks_uri of <Issuer>/.well-known/openid-configuration.
	JWKSURL string
	// RolesClaim is the dot path to the roles: an array of strings, a single string, or an object whose keys
	// are the roles. A claim whose own name has dots (https://example.org/roles) is found by its whole name
	// first. "" = DefaultRolesClaim.
	RolesClaim string
	// RequireAZP: the token must name the client as its authorized party (azp, else client_id). Without it a
	// token that names none is accepted on its audience alone; one that names another client never is.
	RequireAZP bool
	Scopes     []string // for GetAuthConfig; nil = DefaultScopes
}

var (
	// ErrNoToken: the request carries no token at all.
	ErrNoToken = errors.New("sign in first")
	// ErrExpired: a genuine token whose time is up; the app refreshes it.
	ErrExpired = errors.New("the token has expired")
	// ErrInvalid: anything else wrong with the token (signature, issuer, audience, client, type).
	ErrInvalid = errors.New("the token is not valid")
	// ErrUnavailable: the provider's signing keys cannot be fetched right now, so the token cannot be judged.
	ErrUnavailable = errors.New("the signing keys of the identity provider cannot be fetched")
)

// Checker verifies tokens. Safe for concurrent use.
type Checker struct {
	cfg        Config
	audience   string
	rolesClaim string
	requireAZP bool
	keys       *keySet
	now        func() time.Time
}

// New builds a checker with Keycloak's conventions (roles in realm_access.roles, azp required, the audience
// is the client). jwksURL may point at the in-cluster Keycloak; the issuer is still checked against the
// public name; "" reads it from the discovery document. Nothing is fetched until the first token arrives.
// ctx is accepted for symmetry with ll's constructor; key fetches use their own timeout.
func New(_ context.Context, issuer, clientID, jwksURL string) *Checker {
	return NewChecker(Options{Issuer: issuer, ClientID: clientID, JWKSURL: jwksURL, RequireAZP: true})
}

// NewChecker builds a checker. Nothing is fetched until the first token arrives.
func NewChecker(o Options) *Checker {
	issuer := strings.TrimSpace(o.Issuer)
	audience := o.Audience
	if audience == "" {
		audience = o.ClientID
	}
	roles := o.RolesClaim
	if roles == "" {
		roles = DefaultRolesClaim
	}
	scopes := slices.Clone(o.Scopes)
	if len(scopes) == 0 {
		scopes = slices.Clone(DefaultScopes)
	}
	return &Checker{
		cfg:        Config{Enabled: true, Issuer: issuer, ClientID: o.ClientID, Scopes: scopes},
		audience:   audience,
		rolesClaim: roles,
		requireAZP: o.RequireAZP,
		keys:       newKeySet(strings.TrimSpace(o.JWKSURL), issuer),
		now:        time.Now,
	}
}

// Config returns the login settings for AuthService.GetAuthConfig.
func (c *Checker) Config() Config { return c.cfg }

type tokenClaims struct {
	jwt.Claims
	Azp      string `json:"azp"`
	ClientID string `json:"client_id"`
	Typ      string `json:"typ"`
	Name     string `json:"name"`
	Username string `json:"preferred_username"`
	Email    string `json:"email"`
	EmailOK  bool   `json:"email_verified"`
	// Hashes of the access token, the code and the state that only an ID token carries (OpenID Connect Core
	// 3.1.3.6, FAPI): an ID token has the client as its audience and azp, so without these it would pass for
	// an access token wherever the provider does not mark the type (Authentik, Zitadel). Not nonce: Keycloak and
	// Authentik put it into access tokens too.
	AtHash string `json:"at_hash"`
	CHash  string `json:"c_hash"`
	SHash  string `json:"s_hash"`
}

// sameIssuer compares issuers as written, forgiving one trailing slash on either side (Authentik's issuers
// end with one, Keycloak's do not, and a configuration may have it either way).
func sameIssuer(a, b string) bool {
	return a != "" && strings.TrimSuffix(a, "/") == strings.TrimSuffix(b, "/")
}

// Check verifies a bearer token and returns its claims. Errors wrap ErrNoToken, ErrExpired, ErrInvalid or
// ErrUnavailable (test with errors.Is); their text has the details for the log, never for the app.
func (c *Checker) Check(ctx context.Context, raw string) (Claims, error) {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return Claims{}, ErrNoToken
	}
	payload, err := c.keys.verify(ctx, raw)
	if err != nil {
		return Claims{}, err
	}
	var cl tokenClaims
	if err := json.Unmarshal(payload, &cl); err != nil {
		return Claims{}, fmt.Errorf("%w: claims: %v", ErrInvalid, err)
	}
	var all map[string]any
	if err := json.Unmarshal(payload, &all); err != nil {
		return Claims{}, fmt.Errorf("%w: claims: %v", ErrInvalid, err)
	}
	party := cl.Azp
	if party == "" {
		party = cl.ClientID
	}
	now := c.now()
	switch {
	case !sameIssuer(cl.Issuer, c.cfg.Issuer):
		return Claims{}, fmt.Errorf("%w: issued by %q, not %q", ErrInvalid, cl.Issuer, c.cfg.Issuer)
	case !cl.Audience.Contains(c.audience):
		return Claims{}, fmt.Errorf("%w: audience %q lacks %q", ErrInvalid, []string(cl.Audience), c.audience)
	case party == "" && c.requireAZP:
		return Claims{}, fmt.Errorf("%w: the token names no client (azp), %q is required", ErrInvalid, c.cfg.ClientID)
	case party != "" && party != c.cfg.ClientID:
		return Claims{}, fmt.Errorf("%w: issued to client %q, not %q", ErrInvalid, party, c.cfg.ClientID)
	// Keycloak marks access tokens "Bearer"; an ID token ("ID") of the same client would pass every other
	// check, so it is refused by its type. RFC 9068 tokens may say at+jwt.
	case cl.Typ != "" && !strings.EqualFold(cl.Typ, "Bearer") && !strings.EqualFold(cl.Typ, "at+jwt"):
		return Claims{}, fmt.Errorf("%w: a %q token, not an access token", ErrInvalid, cl.Typ)
	case cl.AtHash != "" || cl.CHash != "" || cl.SHash != "":
		return Claims{}, fmt.Errorf("%w: an ID token (it carries at_hash, c_hash or s_hash), not an access token", ErrInvalid)
	case cl.Subject == "":
		return Claims{}, fmt.Errorf("%w: no subject", ErrInvalid)
	case cl.Expiry == nil:
		return Claims{}, fmt.Errorf("%w: no expiry", ErrInvalid)
	case cl.NotBefore != nil && now.Add(notBeforeLeeway).Before(cl.NotBefore.Time()):
		return Claims{}, fmt.Errorf("%w: not valid before %s", ErrInvalid, cl.NotBefore.Time().UTC().Format(time.RFC3339))
	case cl.Expiry.Time().Before(now):
		return Claims{}, fmt.Errorf("%w at %s", ErrExpired, cl.Expiry.Time().UTC().Format(time.RFC3339))
	}
	out := Claims{
		Subject:       cl.Subject,
		Name:          strings.TrimSpace(cl.Name),
		Username:      strings.TrimSpace(cl.Username),
		Email:         strings.TrimSpace(cl.Email),
		EmailVerified: cl.EmailOK,
		Roles:         RolesAt(all, c.rolesClaim),
		Expiry:        cl.Expiry.Time(),
	}
	if cl.IssuedAt != nil {
		out.IssuedAt = cl.IssuedAt.Time()
	}
	return out, nil
}

// RolesAt reads the roles at a dot path of the claims: the whole path as one claim name first (a namespaced
// claim like https://example.org/roles), else claim by claim. The value may be an array (its strings are the
// roles), a string (one role) or an object (its keys are the roles, as Zitadel has them). Anything else, or
// nothing at the path, is no roles.
func RolesAt(claims map[string]any, path string) []string {
	v, ok := claims[path]
	if !ok {
		var cur any = claims
		for _, seg := range strings.Split(path, ".") {
			m, isMap := cur.(map[string]any)
			if !isMap {
				return nil
			}
			if cur, ok = m[seg]; !ok {
				return nil
			}
		}
		v = cur
	}
	var roles []string
	add := func(s string) {
		if s = strings.TrimSpace(s); s != "" && !slices.Contains(roles, s) {
			roles = append(roles, s)
		}
	}
	switch t := v.(type) {
	case []any:
		for _, e := range t {
			if s, ok := e.(string); ok {
				add(s)
			}
		}
	case string:
		add(t)
	case map[string]any:
		keys := make([]string, 0, len(t))
		for k := range t {
			keys = append(keys, k)
		}
		sort.Strings(keys)
		for _, k := range keys {
			add(k)
		}
	}
	return roles
}
