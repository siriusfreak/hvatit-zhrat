// Package rpc is the gRPC API of the app (proto/hvatit/v1). One file per service; server.go wires them.
// Every handler reads the caller with CallerFrom(ctx) (set by the auth interceptor) and must scope all data
// access by Caller.UserID; errors go through Status/StatusReason so the app gets a message in the person's
// language (internal/i18n: `hz-locale` of the call, else the account's) and the machine reason in the
// `hz-reason` trailer; the outermost interceptor marks such messages with the `hz-lang` trailer.
package rpc

import (
	"context"
	"log/slog"
	"net/netip"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/diary"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/feedback"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/speech/whisper"
	"github.com/siriusfreak/hvatit-zhrat/internal/storage/objects"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// Deps is everything the services need. Built once in cmd/foodbot (`foodbot api`).
type Deps struct {
	Store   *postgres.Store
	Objects *objects.Client
	Agent   *agent.Nutritionist // nil only in tests that do not touch the AI
	STT     *whisper.Client     // nil = voice disabled
	Drafts  *diary.Service
	Log     *slog.Logger
	// Foods finds packaged products for SearchFoods (Open Food Facts); nil = history and purchases only.
	Foods FoodSearcher

	Version       string // server version for GetServerInfo
	PublicBaseURL string // PUBLIC_BASE_URL, e.g. https://food.example.org: pages and invites name it
	TelegramBot   string // bot username without @; "" = no Telegram bot, no import from it
	AdminTGIDs    []int64
	// TrustedProxies are the reverse proxies whose x-forwarded-for names the client (TRUSTED_PROXIES), for
	// the limit of wrong invite codes. nil = any loopback, private, link-local or shared address; empty =
	// none (the connection's peer is always the client).
	TrustedProxies []netip.Prefix

	Auth AuthSettings
	// Site is how this server introduces itself (GetServerInfo): its name, operator and contact.
	Site SiteInfo
	// Admin side effects through the Telegram bot (notify admins of new accounts, announcements).
	// nil when the API runs without TELEGRAM_TOKEN.
	Telegram TelegramHooks
	System   SystemInfo

	Now func() time.Time // time.Now in production; fixed in tests

	// quota bounds the model runs of each account (aiquota.go); NewGRPCServer sets it, nil = no bound.
	quota *aiQuota
	// enrichTurns bounds the receipt enrichments running at once in the background (nil = no bound).
	enrichTurns chan struct{}
}

// AuthMode is how the server identifies people (HZ_AUTH).
type AuthMode string

const (
	AuthModeOIDC  AuthMode = "oidc"  // access tokens of an OpenID Connect provider
	AuthModeLocal AuthMode = "local" // the server's own invites and device sessions
	AuthModeOff   AuthMode = "off"   // local development: every call is the dev user
)

type AuthSettings struct {
	// Mode is HZ_AUTH; "" means AuthModeOIDC when Enabled and AuthModeOff otherwise.
	Mode     AuthMode
	Enabled  bool // false = HZ_AUTH=off (dev): every call is the dev user
	Issuer   string
	ClientID string
	Scopes   []string
}

// mode is the effective Mode.
func (a AuthSettings) mode() AuthMode {
	switch {
	case a.Mode != "":
		return a.Mode
	case a.Enabled:
		return AuthModeOIDC
	}
	return AuthModeOff
}

type SystemInfo struct {
	LLMProvider    string // claude | openai (GetSystemStatus)
	ReasoningModel string
	VisionModel    string
	VoiceEnabled   bool
	WebSearch      bool
	// AIProvider says for people who recognises photos and texts (the consent screen, ADR-0002 O5):
	// «Anthropic (Claude)», «OpenAI-совместимая модель (api.example.org)».
	AIProvider string
}

// SiteInfo is what GetServerInfo tells about the server (INSTANCE_NAME, SITE_OPERATOR_NAME, SUPPORT_CONTACT).
type SiteInfo struct {
	InstanceName string // "" = «Хватит жрать»
	OperatorName string // "" = not stated
	Contact      string // "" = none published
}

// TelegramHooks is implemented by the bot side (internal/bot) and is optional.
type TelegramHooks interface {
	// NotifyAdminsNewAccount tells the admins that an app account waits for approval (with approve/block
	// buttons), saying which parts of its identity nobody checked.
	NotifyAdminsNewAccount(ctx context.Context, who accounts.Newcomer) error
	// Announce sends text to every approved Telegram user; returns sent and failed counts.
	Announce(ctx context.Context, text string) (sent, failed int, err error)
	// NotifyAdminsFeedback tells the administrators of a new report (ADR-0006 §6), with its screenshot when there
	// is one. Nothing is sent without administrators in TELEGRAM_ADMIN_USERS.
	NotifyAdminsFeedback(ctx context.Context, n feedback.Notice) error
}

// Caller is the authenticated person of a request.
type Caller struct {
	UserID   int64 // users.tg_user_id (negative for app-only accounts)
	Sub      string
	Name     string
	Username string
	Email    string
	Access   domain.Access
	IsAdmin  bool
	Roles    []string
	Timezone string    // users.timezone (IANA); use LoadLocation(Timezone)
	Locale   string    // users.locale: "ru" | "en", "" = never set; the call's language is i18n.From(ctx)
	TokenExp time.Time // access-token expiry; long streams end with UNAUTHENTICATED at this moment (zero: never)
	Consent  bool      // users.ai_consent_at is set (CaptureService refuses AI inputs without it)
	// Session is the hash of the device session's token (HZ_AUTH=local; nil otherwise): SignOut ends it.
	Session []byte
}

type callerKey struct{}

func WithCaller(ctx context.Context, c Caller) context.Context {
	return context.WithValue(ctx, callerKey{}, c)
}

func CallerFrom(ctx context.Context) (Caller, bool) {
	c, ok := ctx.Value(callerKey{}).(Caller)
	return c, ok
}

// MustCaller returns the caller or an UNAUTHENTICATED error (handlers of authenticated services).
func MustCaller(ctx context.Context) (Caller, error) {
	c, ok := CallerFrom(ctx)
	if !ok || c.UserID == 0 {
		return Caller{}, status.Error(codes.Unauthenticated, i18n.Tr(ctx, "нужно войти", "please sign in"))
	}
	return c, nil
}

// StatusReason builds a gRPC error with a message for the person and sets the `hz-reason` trailer.
func StatusReason(ctx context.Context, code codes.Code, reason hzv1.Reason, msg string) error {
	if reason != hzv1.Reason_REASON_UNSPECIFIED {
		name := hzv1.Reason_name[int32(reason)]
		if len(name) > len("REASON_") {
			name = name[len("REASON_"):]
		}
		_ = grpc.SetTrailer(ctx, metadata.Pairs("hz-reason", name))
	}
	return status.Error(code, msg)
}

// Internal logs err and returns a generic INTERNAL error (never leak internals to the app).
func (d *Deps) Internal(ctx context.Context, what string, err error) error {
	if d.Log != nil {
		d.Log.ErrorContext(ctx, "rpc: "+what, "err", err)
	}
	return status.Error(codes.Internal, i18n.Tr(ctx, "ошибка сервера, попробуйте ещё раз", "server error, please try again"))
}
