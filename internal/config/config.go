// Package config loads runtime configuration from environment variables.
//
// One binary, several commands (docs/app/ADR-0001-app.md, A2; ADR-0002): Load is the Telegram bot
// (`foodbot`, `foodbot bot`), which needs TELEGRAM_TOKEN; LoadAPI is the app's backend (`foodbot api`), where
// the token is optional and the gRPC/HTTP/login settings below come in; `foodbot invite` reads only the
// database and the site (LoadInvite), `foodbot sessions` only the database (LoadSessions).
//
// The names are neutral and no value of one particular installation is a default (ADR-0002, O4): the AI is
// LLM_PROVIDER with ANTHROPIC_API_KEY or OPENAI_* (any OpenAI-compatible server), the photos STORAGE_BACKEND
// with S3_* or STORAGE_DIR, the site PUBLIC_BASE_URL (required by the API) and the texts of its pages. The
// names from before (NEBIUS_* for the OpenAI-compatible model, MINIO_* for the bucket) are still read;
// Config.Deprecated lists the ones in use, for one warning in the startup log.
package config

import (
	"encoding/hex"
	"errors"
	"fmt"
	"log/slog"
	"net"
	"net/netip"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"
)

// Mode is what the process runs as.
type Mode int

const (
	ModeBot Mode = iota // the Telegram bot: long-polls getUpdates
	ModeAPI             // the app's gRPC API and web pages; never polls Telegram
)

// AuthMode is how the API identifies people (HZ_AUTH, ADR-0002 O3).
type AuthMode string

const (
	// AuthOIDC: access tokens of an OpenID Connect provider (Keycloak, Authentik, Zitadel…).
	AuthOIDC AuthMode = "oidc"
	// AuthLocal: the server's own one-time invites and device sessions, no identity provider.
	AuthLocal AuthMode = "local"
	// AuthOff: local development, every call is the dev user.
	AuthOff AuthMode = "off"
)

// LLMProvider is who runs the models (LLM_PROVIDER).
type LLMProvider string

const (
	LLMAnthropic LLMProvider = "anthropic" // Claude, ANTHROPIC_API_KEY and CLAUDE_*
	LLMOpenAI    LLMProvider = "openai"    // any OpenAI-compatible chat-completions server, OPENAI_*
)

// StorageBackend is where photos live (STORAGE_BACKEND).
type StorageBackend string

const (
	StorageS3 StorageBackend = "s3" // an S3-compatible bucket, S3_*
	StorageFS StorageBackend = "fs" // a directory on the server's disk, STORAGE_DIR
)

// Defaults. None of them names a particular installation: what differs between servers (the site, the
// identity provider, the operator) has no default and is required where it is needed.
const (
	DefaultOIDCClientID   = "hvatit"
	DefaultApproveRole    = "hvatit"
	DefaultAdminRole      = "hvatit-admin"
	DefaultOIDCRolesClaim = "realm_access.roles"
	DefaultGRPCAddr       = ":9090"
	DefaultHTTPAddr       = ":8080"
	DefaultDevUserID      = -1
	DefaultInstanceName   = "Хватит жрать"
	DefaultOpenAIBaseURL  = "https://api.openai.com/v1"
	DefaultS3Bucket       = "foodbot"
	DefaultS3Region       = "us-east-1"
	DefaultDatabaseURL    = "postgres://postgres:postgres@localhost:5432/foodbot?sslmode=disable"
)

// DefaultOIDCScopes are what the app asks the provider for: an id, the name and e-mail, and offline_access,
// so a login outlives the provider's browser session.
var DefaultOIDCScopes = []string{"openid", "profile", "email", "offline_access"}

// Deprecation is an old variable name that was read for its new one.
type Deprecation struct {
	Old, New string
	// Ignored: both are set and differ; the new name wins and the old one is ignored.
	Ignored bool
}

func (d Deprecation) String() string {
	if d.Ignored {
		return d.Old + " (ignored: " + d.New + " is set)"
	}
	return d.Old + " → " + d.New
}

type Config struct {
	Mode Mode

	TelegramToken string
	// TelegramAdminUsers are the seed users who are always allowed AND can
	// approve/reject newcomers. Everyone else starts as 'pending' and needs
	// an admin's approval. Falls back to TELEGRAM_ALLOWED_USERS for
	// backward compatibility (the previously-allowlisted user becomes admin).
	TelegramAdminUsers []int64

	DatabaseURL string

	// LLMProvider runs all three model roles — reasoning, fast, vision. LLM_PROVIDER, by default anthropic
	// when ANTHROPIC_API_KEY is set and openai otherwise (rolling back from Claude means dropping the key).
	LLMProvider LLMProvider

	// Claude (Anthropic Messages API), LLM_PROVIDER=anthropic.
	AnthropicAPIKey   string
	ClaudeModel       string // reasoning agent
	ClaudeFastModel   string // bulk structured work
	ClaudeVisionModel string // analyze_images + receipt probe
	// ClaudeEffort is output_config.effort for all three (low|medium|high|xhigh|max): Claude 5.5 models
	// always think adaptively, effort is the only depth control.
	ClaudeEffort string

	// An OpenAI-compatible chat-completions server (OpenAI, OpenRouter, vLLM, Ollama…), LLM_PROVIDER=openai.
	// OPENAI_*; the old names NEBIUS_* are read as well.
	OpenAIAPIKey  string // optional for a server of your own; required for api.openai.com
	OpenAIBaseURL string // default DefaultOpenAIBaseURL
	OpenAIModel   string // the reasoning model (text-only is fine — vision goes through a tool)
	// OpenAIFastModel does bulk structured work — decoding receipt lines, pulling figures out of web pages —
	// where a reasoning model only costs time. Empty means the reasoning model does it too.
	OpenAIFastModel string
	// The vision model of the analyze_images tool: same key; the base URL and the model may differ from the
	// main one (default: the same server, OpenAIModel).
	OpenAIVisionBaseURL string
	OpenAIVisionModel   string
	// OpenAIReasoningEffort is sent as reasoning_effort to the models ("low" by default; a server that does
	// not know it answers 400 once and it is dropped). "off" disables it.
	OpenAIReasoningEffort string
	// How people are told who runs the OpenAI-compatible model (the consent screen, the privacy policy):
	// OPENAI_PROVIDER_NAME names it («OpenRouter», «OpenAI»; "" = «OpenAI-совместимая модель»), and
	// OPENAI_SELF_HOSTED=true declares it runs on the operator's own servers — only then do the pages say that
	// photos and texts stay in the operator's infrastructure.
	OpenAIProviderName string
	OpenAISelfHosted   bool

	// Optional: Tavily web-search API key. If set, agent gets a
	// search_nutrition tool for digging up exotic product info that
	// Open Food Facts can't answer.
	TavilyAPIKey string

	// Optional: OpenAI-compatible speech-to-text for voice messages. Empty
	// base URL turns the feature off; the bot then asks for text instead of
	// failing. Points at an in-cluster service, so no API key by default.
	WhisperBaseURL  string
	WhisperModel    string
	WhisperLanguage string
	WhisperAPIKey   string
	// WhisperSelfHosted (WHISPER_SELF_HOSTED=true): the operator declares speech-to-text runs on their own
	// servers; otherwise the privacy policy names the service's host.
	WhisperSelfHosted bool

	// Photo storage: StorageS3 (S3_*; the old names MINIO_* are read as well) or StorageFS (StorageDir).
	StorageBackend StorageBackend
	S3Endpoint     string // "host:port" — no scheme (an http(s):// one is accepted and sets S3UseSSL)
	S3AccessKey    string
	S3SecretKey    string
	S3Bucket       string
	S3UseSSL       bool
	S3InsecureTLS  bool // skip TLS verify (self-signed in-cluster cert)
	S3Region       string
	StorageDir     string // absolute

	MaxToolCalls int
	LogLevel     slog.Level

	// PublicBaseURL is the app's site (PUBLIC_BASE_URL, no trailing slash): the bot's /app links to
	// <PublicBaseURL>/link#code=…, the API names its pages and invites with it. Required by the API; the
	// bot runs without it, with /app off.
	PublicBaseURL string

	// The texts of the pages and of GetServerInfo (ADR-0002, O4–O5).
	InstanceName     string // INSTANCE_NAME, default «Хватит жрать»
	SiteOperatorName string // SITE_OPERATOR_NAME: who runs this server (the data controller); "" = not stated
	SupportContact   string // SUPPORT_CONTACT: an e-mail address or a URL; "" = none published
	DataLocation     string // DATA_LOCATION: where the data is stored, e.g. «Германия»; "" = not stated
	// How long the server's logs and the database backups are kept, as the privacy policy states it:
	// LOG_RETENTION («30 дней»), BACKUP_RETENTION («до 6 месяцев»); "" = the criteria instead of a period.
	LogRetention    string
	BackupRetention string
	// FeedbackRetentionDays: the people's reports an administrator marked done are removed this many days after
	// they came (FEEDBACK_RETENTION_DAYS, default 180; 0 = kept until the account is deleted). ADR-0006 §1.1.
	FeedbackRetentionDays int
	PagesDir              string // PAGES_DIR: templates that override the embedded pages; "" = none

	// OFFUserAgent is the User-Agent of Open Food Facts requests (OFF_USER_AGENT); "" = the program's own,
	// "hvatit-zhrat/<version> (+<PUBLIC_BASE_URL>)".
	OFFUserAgent string

	// Deprecated are the old variable names this configuration was read from (or that were ignored).
	Deprecated []Deprecation

	// --- API mode only (LoadAPI) ---

	// GRPCAddr and HTTPAddr are where the API listens, normalised to "[::]:port" when the host is empty
	// or 0.0.0.0: on an IPv6-only network (some clusters are) an IPv4 wildcard would be unreachable.
	GRPCAddr string
	HTTPAddr string
	// AuthMode is HZ_AUTH: oidc (default), local or off. AuthEnabled is AuthMode != off. HZ_AUTH=off is local
	// development: every call is the user DevUserID (HZ_DEV_USER_ID, default -1), created approved with consent.
	AuthMode    AuthMode
	AuthEnabled bool
	DevUserID   int64
	// DevListenAny: HZ_AUTH=off and a listen address beyond this machine, allowed by HZ_DEV_LISTEN_ANY=1 or
	// because the server runs in a container (whose ports decide who reaches it). Otherwise a server
	// without login listens on localhost only: every caller would be an administrator.
	DevListenAny bool
	// OpenID Connect (HZ_AUTH=oidc): tokens must come from OIDCIssuer (kept exactly as given: the app compares
	// it with the provider's discovery document) for the client OIDCClientID, carry OIDCAudience in aud and,
	// with OIDCRequireAZP, name the client in azp (or client_id, RFC 9068). Keys from OIDCJWKSURL ("" = the
	// jwks_uri of the provider's discovery document; in k8s it may be the in-cluster provider, while iss is
	// still the public name).
	OIDCIssuer     string
	OIDCClientID   string
	OIDCJWKSURL    string
	OIDCAudience   string
	OIDCRolesClaim string // dot path to the roles: realm_access.roles (Keycloak), groups (Authentik), …
	OIDCRequireAZP bool
	OIDCScopes     []string
	// Roles that skip the approval (OIDCApproveRole) or make an administrator of the app (OIDCAdminRole).
	OIDCApproveRole string
	OIDCAdminRole   string
	// Draft workers of this process and the cap of automatic photo drafts per person and day.
	DraftWorkers     int
	AutoDraftsPerDay int
	// FakeAgent (HZ_FAKE_AGENT=1) makes deterministic drafts without an LLM: e2e tests and development.
	// The LLM keys are then optional.
	FakeAgent bool
	// Reflection (HZ_REFLECTION=1) registers gRPC reflection, for grpcurl.
	Reflection bool
	// Universal Links / App Links: /.well-known/* answer 404 while these are empty.
	AppleTeamID string
	// Where people install the app from, for the page /beta: IOS_APP_URL (TestFlight or the App Store),
	// ANDROID_APP_URL (Google Play, a test's opt-in page or an APK) and ANDROID_TESTERS_URL (the group a closed
	// test wants people in first). All empty = no page.
	IOSAppURL         string
	AndroidAppURL     string
	AndroidTestersURL string
	AndroidCertSHA256 []string // upper-case colon form "AB:CD:…", one per signing key
	// TelegramBotUsername is the bot's @username without "@": the API reports a Telegram import only when it
	// is set (the bot is optional, ADR-0002 O8).
	TelegramBotUsername string
	// TrustedProxies (TRUSTED_PROXIES: addresses or CIDR prefixes, or "none") are the reverse proxies whose
	// x-forwarded-for names the client, for the limit of wrong invite codes. nil = any loopback, private,
	// link-local or shared address (a proxy in a Docker network or a cluster); empty = none.
	TrustedProxies []netip.Prefix
}

// Load reads the configuration of the Telegram bot (`foodbot`, `foodbot bot`): TELEGRAM_TOKEN is required.
func Load() (*Config, error) { return load(ModeBot) }

// LoadAPI reads the configuration of the app's backend (`foodbot api`): TELEGRAM_TOKEN is optional (it is
// only used to send: admin notices and announcements), PUBLIC_BASE_URL is required and the API variables of
// ADR-0001 and ADR-0002 apply.
func LoadAPI() (*Config, error) { return load(ModeAPI) }

// CommandConfig is what the one-shot commands of HZ_AUTH=local need: the database, and for `foodbot invite`
// the site the join link points at.
type CommandConfig struct {
	DatabaseURL   string
	PublicBaseURL string
	// AuthMode is HZ_AUTH when set ("" otherwise): the invite works only on a server with HZ_AUTH=local.
	AuthMode   AuthMode
	LogLevel   slog.Level
	Deprecated []Deprecation
}

// LoadInvite reads the configuration of `foodbot invite`: DATABASE_URL and PUBLIC_BASE_URL are required (no
// default database here: an invite written to the wrong one would be a silent failure).
func LoadInvite() (*CommandConfig, error) {
	e := &env{}
	cfg, err := loadCommand(e, "the invite is for")
	if err != nil {
		return nil, err
	}
	raw := e.get("PUBLIC_BASE_URL")
	if raw == "" {
		return nil, errors.New("PUBLIC_BASE_URL is required: the join link is <PUBLIC_BASE_URL>/join#code=…")
	}
	base, err := parsePublicBaseURL(raw)
	if err != nil {
		return nil, err
	}
	cfg.PublicBaseURL = base
	cfg.Deprecated = e.deprecated
	return cfg, nil
}

// LoadSessions reads the configuration of `foodbot sessions`: DATABASE_URL is required.
func LoadSessions() (*CommandConfig, error) {
	e := &env{}
	cfg, err := loadCommand(e, "whose device sessions these are")
	if err != nil {
		return nil, err
	}
	cfg.Deprecated = e.deprecated
	return cfg, nil
}

// LoadOpenSignup reads the configuration of `foodbot open-signup`: DATABASE_URL is required.
func LoadOpenSignup() (*CommandConfig, error) {
	e := &env{}
	cfg, err := loadCommand(e, "whose door this is")
	if err != nil {
		return nil, err
	}
	cfg.Deprecated = e.deprecated
	return cfg, nil
}

// loadCommand reads what every command needs: DATABASE_URL (no default database here: the right command on
// the wrong database would be a silent failure) and HZ_AUTH when set.
func loadCommand(e *env, what string) (*CommandConfig, error) {
	cfg := &CommandConfig{DatabaseURL: e.get("DATABASE_URL"), LogLevel: parseLogLevel(os.Getenv("LOG_LEVEL"))}
	if cfg.DatabaseURL == "" {
		return nil, fmt.Errorf("DATABASE_URL is required: the database of the server %s", what)
	}
	if v := strings.ToLower(e.get("HZ_AUTH")); v != "" {
		mode, err := parseAuthMode(v)
		if err != nil {
			return nil, err
		}
		cfg.AuthMode = mode
	}
	return cfg, nil
}

func load(mode Mode) (*Config, error) {
	e := &env{}
	cfg := &Config{
		Mode:            mode,
		TelegramToken:   e.get("TELEGRAM_TOKEN"),
		DatabaseURL:     orDefault(e.get("DATABASE_URL"), DefaultDatabaseURL),
		TavilyAPIKey:    e.get("TAVILY_API_KEY"),
		WhisperBaseURL:  e.get("WHISPER_BASE_URL"),
		WhisperModel:    e.get("WHISPER_MODEL"),
		WhisperLanguage: orDefault(e.get("WHISPER_LANGUAGE"), "ru"),
		WhisperAPIKey:   e.get("WHISPER_API_KEY"),
		LogLevel:        parseLogLevel(os.Getenv("LOG_LEVEL")),
	}
	var err error
	if cfg.WhisperSelfHosted, err = parseBool("WHISPER_SELF_HOSTED", e.get("WHISPER_SELF_HOSTED"), false); err != nil {
		return nil, err
	}

	// Admins: TELEGRAM_ADMIN_USERS, falling back to TELEGRAM_ALLOWED_USERS.
	adminsRaw := e.get("TELEGRAM_ADMIN_USERS")
	if adminsRaw == "" {
		adminsRaw = e.get("TELEGRAM_ALLOWED_USERS")
	}
	for _, s := range strings.Split(adminsRaw, ",") {
		s = strings.TrimSpace(s)
		if s == "" {
			continue
		}
		id, err := strconv.ParseInt(s, 10, 64)
		if err != nil {
			return nil, fmt.Errorf("invalid TELEGRAM_ADMIN_USERS entry %q: %w", s, err)
		}
		cfg.TelegramAdminUsers = append(cfg.TelegramAdminUsers, id)
	}

	maxTools := e.get("MAX_TOOL_CALLS")
	if maxTools == "" {
		cfg.MaxToolCalls = 8
	} else {
		n, err := strconv.Atoi(maxTools)
		if err != nil {
			return nil, fmt.Errorf("invalid MAX_TOOL_CALLS: %w", err)
		}
		if n < 1 {
			return nil, fmt.Errorf("MAX_TOOL_CALLS must be >= 1")
		}
		cfg.MaxToolCalls = n
	}

	if raw := e.get("PUBLIC_BASE_URL"); raw != "" {
		base, err := parsePublicBaseURL(raw)
		if err != nil {
			return nil, err
		}
		cfg.PublicBaseURL = base
	} else if mode == ModeAPI {
		return nil, errors.New("PUBLIC_BASE_URL is required: the address of this server's site as people open it, " +
			"e.g. https://food.example.org (the pages, the invites and the app's links name it)")
	}
	if err := loadSite(cfg, e, mode); err != nil {
		return nil, err
	}

	needModel := true
	if mode == ModeAPI {
		if err := loadAPI(cfg, e); err != nil {
			return nil, err
		}
		needModel = !cfg.FakeAgent // the API's drafts can be faked; the bot always talks to a model
	} else if cfg.TelegramToken == "" {
		return nil, fmt.Errorf("TELEGRAM_TOKEN is required")
	}
	if err := loadLLM(cfg, e, needModel); err != nil {
		return nil, err
	}
	if err := loadStorage(cfg, e); err != nil {
		return nil, err
	}
	cfg.Deprecated = e.deprecated
	return cfg, nil
}

// loadLLM reads the provider and its models. needModel: a model must be usable (the bot, and the API unless
// its drafts are faked).
func loadLLM(cfg *Config, e *env, needModel bool) error {
	cfg.AnthropicAPIKey = e.get("ANTHROPIC_API_KEY")
	cfg.ClaudeModel = orDefault(e.get("CLAUDE_MODEL"), "claude-sonnet-5-5")
	cfg.ClaudeFastModel = orDefault(e.get("CLAUDE_FAST_MODEL"), "claude-haiku-5-5")
	cfg.ClaudeVisionModel = orDefault(e.get("CLAUDE_VISION_MODEL"), "claude-sonnet-5-5")
	cfg.ClaudeEffort = strings.ToLower(orDefault(e.get("CLAUDE_EFFORT"), "low"))

	cfg.OpenAIAPIKey = e.get("OPENAI_API_KEY", "NEBIUS_API_KEY")
	base := strings.TrimRight(e.get("OPENAI_BASE_URL", "NEBIUS_BASE_URL"), "/")
	ownServer := base != ""
	cfg.OpenAIBaseURL = orDefault(base, DefaultOpenAIBaseURL)
	cfg.OpenAIModel = e.get("OPENAI_MODEL", "NEBIUS_MODEL")
	cfg.OpenAIFastModel = e.get("OPENAI_FAST_MODEL", "NEBIUS_FAST_MODEL")
	cfg.OpenAIVisionBaseURL = orDefault(strings.TrimRight(e.get("OPENAI_VISION_BASE_URL", "NEBIUS_VISION_BASE_URL"), "/"), cfg.OpenAIBaseURL)
	cfg.OpenAIVisionModel = orDefault(e.get("OPENAI_VISION_MODEL", "NEBIUS_VISION_MODEL"), cfg.OpenAIModel)
	switch v := strings.ToLower(e.get("OPENAI_REASONING_EFFORT", "NEBIUS_REASONING_EFFORT")); v {
	case "":
		cfg.OpenAIReasoningEffort = "low"
	case "off", "none", "0", "false":
		cfg.OpenAIReasoningEffort = ""
	default:
		cfg.OpenAIReasoningEffort = v
	}
	var err error
	if cfg.OpenAIProviderName, err = plainText("OPENAI_PROVIDER_NAME", e.get("OPENAI_PROVIDER_NAME"), 80); err != nil {
		return err
	}
	if cfg.OpenAISelfHosted, err = parseBool("OPENAI_SELF_HOSTED", e.get("OPENAI_SELF_HOSTED"), false); err != nil {
		return err
	}

	switch p := LLMProvider(strings.ToLower(e.get("LLM_PROVIDER"))); p {
	case "":
		cfg.LLMProvider = LLMOpenAI
		if cfg.AnthropicAPIKey != "" {
			cfg.LLMProvider = LLMAnthropic
		}
	case LLMAnthropic, LLMOpenAI:
		cfg.LLMProvider = p
	default:
		return fmt.Errorf("invalid LLM_PROVIDER %q: want anthropic or openai", p)
	}

	if cfg.LLMProvider == LLMAnthropic {
		if !slices.Contains(claudeEfforts, cfg.ClaudeEffort) {
			return fmt.Errorf("invalid CLAUDE_EFFORT %q: want one of %s", cfg.ClaudeEffort, strings.Join(claudeEfforts, ", "))
		}
		if needModel && cfg.AnthropicAPIKey == "" {
			return errors.New("LLM_PROVIDER=anthropic needs ANTHROPIC_API_KEY")
		}
		return nil
	}
	for _, u := range []struct{ key, val string }{{"OPENAI_BASE_URL", cfg.OpenAIBaseURL}, {"OPENAI_VISION_BASE_URL", cfg.OpenAIVisionBaseURL}} {
		if err := checkHTTPURL(u.key, u.val); err != nil {
			return err
		}
	}
	if !needModel {
		return nil
	}
	if cfg.OpenAIModel == "" {
		return errors.New("no AI model is configured: set ANTHROPIC_API_KEY to run on Claude, or OPENAI_MODEL " +
			"(with OPENAI_API_KEY and, for a server other than OpenAI's, OPENAI_BASE_URL) for an OpenAI-compatible one")
	}
	if cfg.OpenAIAPIKey == "" && !ownServer {
		return fmt.Errorf("OPENAI_API_KEY is required for %s (a server of your own without a key: set OPENAI_BASE_URL)", DefaultOpenAIBaseURL)
	}
	return nil
}

// loadStorage reads where photos live: STORAGE_BACKEND, by default s3 when S3_ENDPOINT is set and fs when
// only STORAGE_DIR is.
func loadStorage(cfg *Config, e *env) error {
	cfg.S3Endpoint = e.get("S3_ENDPOINT", "MINIO_ENDPOINT")
	cfg.S3AccessKey = e.get("S3_ACCESS_KEY", "MINIO_ACCESS_KEY")
	cfg.S3SecretKey = e.get("S3_SECRET_KEY", "MINIO_SECRET_KEY")
	cfg.S3Bucket = orDefault(e.get("S3_BUCKET", "MINIO_BUCKET"), DefaultS3Bucket)
	cfg.S3Region = orDefault(e.get("S3_REGION", "MINIO_REGION"), DefaultS3Region)
	useSSL := e.get("S3_USE_SSL", "MINIO_USE_SSL")
	insecure := e.get("S3_INSECURE_TLS", "MINIO_INSECURE_TLS")
	dir := e.get("STORAGE_DIR")

	switch b := StorageBackend(strings.ToLower(e.get("STORAGE_BACKEND"))); b {
	case "":
		switch {
		case cfg.S3Endpoint != "":
			cfg.StorageBackend = StorageS3
		case dir != "":
			cfg.StorageBackend = StorageFS
		default:
			return errors.New("photo storage is not configured: STORAGE_BACKEND=fs with STORAGE_DIR (a directory on this " +
				"server), or STORAGE_BACKEND=s3 with S3_ENDPOINT, S3_ACCESS_KEY and S3_SECRET_KEY")
		}
	case StorageS3, StorageFS:
		cfg.StorageBackend = b
	default:
		return fmt.Errorf("invalid STORAGE_BACKEND %q: want s3 or fs", b)
	}

	if cfg.StorageBackend == StorageFS {
		if dir == "" {
			return errors.New("STORAGE_BACKEND=fs needs STORAGE_DIR: the directory the photos are kept in")
		}
		abs, err := filepath.Abs(dir)
		if err != nil {
			return fmt.Errorf("invalid STORAGE_DIR %q: %w", dir, err)
		}
		if filepath.Dir(abs) == abs {
			return fmt.Errorf("invalid STORAGE_DIR %q: not the root of the filesystem, a directory of its own", dir)
		}
		cfg.StorageDir = abs
		return nil
	}

	sslDefault := true
	if strings.Contains(cfg.S3Endpoint, "://") {
		u, err := url.Parse(cfg.S3Endpoint)
		if err != nil || u.Host == "" || (u.Path != "" && u.Path != "/") || u.RawQuery != "" || u.User != nil ||
			(u.Scheme != "http" && u.Scheme != "https") {
			return fmt.Errorf("invalid S3_ENDPOINT %q: want host:port, or http(s)://host:port without a path", cfg.S3Endpoint)
		}
		sslDefault = u.Scheme == "https"
		if useSSL != "" && parseBoolDefault(useSSL, sslDefault) != sslDefault {
			return fmt.Errorf("S3_USE_SSL=%s contradicts the scheme of S3_ENDPOINT %q", useSSL, cfg.S3Endpoint)
		}
		cfg.S3Endpoint = u.Host
	}
	cfg.S3UseSSL = parseBoolDefault(useSSL, sslDefault)
	cfg.S3InsecureTLS = parseBoolDefault(insecure, false)
	var missing []string
	for _, v := range []struct{ key, val string }{{"S3_ENDPOINT", cfg.S3Endpoint}, {"S3_ACCESS_KEY", cfg.S3AccessKey}, {"S3_SECRET_KEY", cfg.S3SecretKey}} {
		if v.val == "" {
			missing = append(missing, v.key)
		}
	}
	if len(missing) > 0 {
		return fmt.Errorf("STORAGE_BACKEND=s3 needs %s (the old names MINIO_ENDPOINT, MINIO_ACCESS_KEY, "+
			"MINIO_SECRET_KEY are read too); or STORAGE_BACKEND=fs with STORAGE_DIR", strings.Join(missing, ", "))
	}
	return nil
}

// loadSite reads the texts of the pages and of GetServerInfo (PAGES_DIR only for the API, which serves them).
func loadSite(cfg *Config, e *env, mode Mode) error {
	var err error
	if cfg.InstanceName, err = plainText("INSTANCE_NAME", e.get("INSTANCE_NAME"), 64); err != nil {
		return err
	}
	cfg.InstanceName = orDefault(cfg.InstanceName, DefaultInstanceName)
	if cfg.SiteOperatorName, err = plainText("SITE_OPERATOR_NAME", e.get("SITE_OPERATOR_NAME"), 200); err != nil {
		return err
	}
	if cfg.SupportContact, err = plainText("SUPPORT_CONTACT", e.get("SUPPORT_CONTACT"), 200); err != nil {
		return err
	}
	if cfg.DataLocation, err = plainText("DATA_LOCATION", e.get("DATA_LOCATION"), 200); err != nil {
		return err
	}
	if cfg.LogRetention, err = plainText("LOG_RETENTION", e.get("LOG_RETENTION"), 100); err != nil {
		return err
	}
	if cfg.BackupRetention, err = plainText("BACKUP_RETENTION", e.get("BACKUP_RETENTION"), 100); err != nil {
		return err
	}
	if cfg.FeedbackRetentionDays, err = intInRange(e, "FEEDBACK_RETENTION_DAYS", 180, 0, 3650); err != nil {
		return err
	}
	if dir := e.get("PAGES_DIR"); dir != "" && mode == ModeAPI {
		fi, err := os.Stat(dir)
		if err != nil || !fi.IsDir() {
			return fmt.Errorf("invalid PAGES_DIR %q: not a directory (it holds *.tmpl that override the embedded pages)", dir)
		}
		cfg.PagesDir = dir
	}
	ua := e.get("OFF_USER_AGENT")
	if len(ua) > 200 || strings.IndexFunc(ua, func(r rune) bool { return r < 0x20 || r > 0x7e }) >= 0 {
		return fmt.Errorf("invalid OFF_USER_AGENT: printable ASCII, at most 200 characters (Open Food Facts asks for \"App/1.0 (contact)\")")
	}
	cfg.OFFUserAgent = ua
	return nil
}

// loadAPI reads the variables of `foodbot api` into cfg.
func loadAPI(cfg *Config, e *env) error {
	var err error
	if cfg.GRPCAddr, err = listenAddr(e, "GRPC_ADDR", DefaultGRPCAddr); err != nil {
		return err
	}
	if cfg.HTTPAddr, err = listenAddr(e, "HTTP_ADDR", DefaultHTTPAddr); err != nil {
		return err
	}
	if cfg.GRPCAddr == cfg.HTTPAddr {
		return fmt.Errorf("GRPC_ADDR and HTTP_ADDR must differ, both are %q", cfg.GRPCAddr)
	}

	if cfg.AuthMode, err = parseAuthMode(orDefault(strings.ToLower(e.get("HZ_AUTH")), string(AuthOIDC))); err != nil {
		return err
	}
	cfg.AuthEnabled = cfg.AuthMode != AuthOff
	if !cfg.AuthEnabled {
		if err := cfg.devListen(); err != nil {
			return err
		}
	}
	cfg.DevUserID = DefaultDevUserID
	if v := e.get("HZ_DEV_USER_ID"); v != "" {
		id, err := strconv.ParseInt(v, 10, 64)
		if err != nil || id == 0 {
			return fmt.Errorf("invalid HZ_DEV_USER_ID %q: want a non-zero integer (negative = an app-only user)", v)
		}
		cfg.DevUserID = id
	}
	if cfg.AuthMode == AuthOIDC {
		if err := loadOIDC(cfg, e); err != nil {
			return err
		}
	}

	if cfg.DraftWorkers, err = intInRange(e, "DRAFT_WORKERS", 2, 1, 64); err != nil {
		return err
	}
	if cfg.AutoDraftsPerDay, err = intInRange(e, "AUTO_DRAFTS_PER_DAY", 40, 1, 10000); err != nil {
		return err
	}
	cfg.FakeAgent = parseBoolDefault(e.get("HZ_FAKE_AGENT"), false)
	cfg.Reflection = parseBoolDefault(e.get("HZ_REFLECTION"), false)

	for name, to := range map[string]*string{"IOS_APP_URL": &cfg.IOSAppURL, "ANDROID_APP_URL": &cfg.AndroidAppURL,
		"ANDROID_TESTERS_URL": &cfg.AndroidTestersURL} {
		if *to, err = parseInstallURL(name, e.get(name)); err != nil {
			return err
		}
	}
	if cfg.AppleTeamID, err = parseAppleTeamID(e.get("APPLE_TEAM_ID")); err != nil {
		return err
	}
	if cfg.AndroidCertSHA256, err = parseCertFingerprints(e.get("ANDROID_CERT_SHA256")); err != nil {
		return err
	}
	if cfg.TelegramBotUsername, err = parseBotUsername(e.get("TELEGRAM_BOT_USERNAME")); err != nil {
		return err
	}
	if cfg.TrustedProxies, err = parseTrustedProxies(e.get("TRUSTED_PROXIES")); err != nil {
		return err
	}
	return nil
}

// parseTrustedProxies reads TRUSTED_PROXIES: addresses or CIDR prefixes separated by commas or spaces
// ("127.0.0.1, ::1, 172.18.0.0/16"), or "none". "" = nil (the default set).
func parseTrustedProxies(raw string) ([]netip.Prefix, error) {
	raw = strings.TrimSpace(raw)
	switch strings.ToLower(raw) {
	case "":
		return nil, nil
	case "none":
		return []netip.Prefix{}, nil
	}
	out := []netip.Prefix{}
	for _, f := range strings.FieldsFunc(raw, func(r rune) bool { return r == ',' || r == ' ' || r == '\t' }) {
		var p netip.Prefix
		if strings.Contains(f, "/") {
			var err error
			if p, err = netip.ParsePrefix(f); err != nil {
				return nil, fmt.Errorf("invalid TRUSTED_PROXIES entry %q: want an address or a CIDR prefix, e.g. 172.18.0.0/16", f)
			}
			p = p.Masked()
		} else {
			a, err := netip.ParseAddr(f)
			if err != nil {
				return nil, fmt.Errorf("invalid TRUSTED_PROXIES entry %q: want an address or a CIDR prefix, e.g. 172.18.0.0/16", f)
			}
			a = a.Unmap()
			p = netip.PrefixFrom(a, a.BitLen())
		}
		if p.Addr().Is4In6() {
			p = netip.PrefixFrom(p.Addr().Unmap(), max(p.Bits()-96, 0))
		}
		if !slices.Contains(out, p) {
			out = append(out, p)
		}
	}
	return out, nil
}

// loadOIDC reads the settings of HZ_AUTH=oidc: the provider is required, everything else has a default.
func loadOIDC(cfg *Config, e *env) error {
	cfg.OIDCIssuer = e.get("OIDC_ISSUER")
	if cfg.OIDCIssuer == "" {
		return errors.New("OIDC_ISSUER is required with HZ_AUTH=oidc (the default): the issuer URL of your OpenID " +
			"Connect provider, e.g. https://id.example.org/realms/main; or HZ_AUTH=local for invites without a provider")
	}
	if err := checkHTTPURL("OIDC_ISSUER", cfg.OIDCIssuer); err != nil {
		return err
	}
	if u, _ := url.Parse(cfg.OIDCIssuer); u.RawQuery != "" || u.Fragment != "" {
		return fmt.Errorf("invalid OIDC_ISSUER %q: an issuer has no query or fragment", cfg.OIDCIssuer)
	}
	cfg.OIDCClientID = orDefault(e.get("OIDC_CLIENT_ID"), DefaultOIDCClientID)
	cfg.OIDCJWKSURL = e.get("OIDC_JWKS_URL")
	if cfg.OIDCJWKSURL != "" {
		if err := checkHTTPURL("OIDC_JWKS_URL", cfg.OIDCJWKSURL); err != nil {
			return err
		}
	}
	cfg.OIDCAudience = orDefault(e.get("OIDC_AUDIENCE"), cfg.OIDCClientID)
	cfg.OIDCRolesClaim = orDefault(e.get("OIDC_ROLES_CLAIM"), DefaultOIDCRolesClaim)
	if strings.HasPrefix(cfg.OIDCRolesClaim, ".") || strings.HasSuffix(cfg.OIDCRolesClaim, ".") || strings.Contains(cfg.OIDCRolesClaim, "..") {
		return fmt.Errorf("invalid OIDC_ROLES_CLAIM %q: a dot path of claim names, e.g. realm_access.roles or groups", cfg.OIDCRolesClaim)
	}
	var err error
	if cfg.OIDCRequireAZP, err = parseBool("OIDC_REQUIRE_AZP", e.get("OIDC_REQUIRE_AZP"), true); err != nil {
		return err
	}
	cfg.OIDCScopes = slices.Clone(DefaultOIDCScopes)
	if raw := e.get("OIDC_SCOPES"); raw != "" {
		cfg.OIDCScopes = nil
		for _, s := range strings.FieldsFunc(raw, func(r rune) bool { return r == ' ' || r == ',' || r == '\t' }) {
			if !slices.Contains(cfg.OIDCScopes, s) {
				cfg.OIDCScopes = append(cfg.OIDCScopes, s)
			}
		}
		if !slices.Contains(cfg.OIDCScopes, "openid") {
			return fmt.Errorf("invalid OIDC_SCOPES %q: an OpenID Connect login needs the scope openid", raw)
		}
	}
	cfg.OIDCApproveRole = orDefault(e.get("OIDC_APPROVE_ROLE"), DefaultApproveRole)
	cfg.OIDCAdminRole = orDefault(e.get("OIDC_ADMIN_ROLE"), DefaultAdminRole)
	return nil
}

func parseAuthMode(v string) (AuthMode, error) {
	switch m := AuthMode(strings.ToLower(strings.TrimSpace(v))); m {
	case AuthOIDC, AuthLocal, AuthOff:
		return m, nil
	}
	return "", fmt.Errorf("invalid HZ_AUTH %q: want oidc, local or off", v)
}

// claudeEfforts are the output_config.effort values the API accepts.
var claudeEfforts = []string{"low", "medium", "high", "xhigh", "max"}

// UseClaude reports whether the models run on Claude rather than on an OpenAI-compatible server.
func (c *Config) UseClaude() bool { return c.LLMProvider == LLMAnthropic }

// DeprecatedNames lists the old variable names in use, for the startup log ("" when there are none).
func (c *Config) DeprecatedNames() string { return deprecatedNames(c.Deprecated) }

func deprecatedNames(ds []Deprecation) string {
	parts := make([]string, 0, len(ds))
	for _, d := range ds {
		parts = append(parts, d.String())
	}
	return strings.Join(parts, ", ")
}

// DeprecatedNames lists the old variable names in use, for the log ("" when there are none).
func (c *CommandConfig) DeprecatedNames() string { return deprecatedNames(c.Deprecated) }

// env reads variables (trimmed) and remembers which old names it read.
type env struct{ deprecated []Deprecation }

// get reads name; when it is unset or blank, the first of the old names that is set, recorded as
// deprecated. An old name set next to the new one is recorded too (as ignored when the two differ).
func (e *env) get(name string, old ...string) string {
	v := strings.TrimSpace(os.Getenv(name))
	for _, o := range old {
		ov := strings.TrimSpace(os.Getenv(o))
		switch {
		case ov == "":
		case v == "":
			v = ov
			e.deprecated = append(e.deprecated, Deprecation{Old: o, New: name})
		default:
			e.deprecated = append(e.deprecated, Deprecation{Old: o, New: name, Ignored: ov != v})
		}
	}
	return v
}

func orDefault(v, def string) string {
	if v == "" {
		return def
	}
	return v
}

func parseBoolDefault(s string, def bool) bool {
	switch strings.ToLower(strings.TrimSpace(s)) {
	case "":
		return def
	case "1", "true", "yes", "on":
		return true
	case "0", "false", "no", "off":
		return false
	default:
		return def
	}
}

// parseBool is parseBoolDefault that refuses a value it does not understand.
func parseBool(key, s string, def bool) (bool, error) {
	switch strings.ToLower(strings.TrimSpace(s)) {
	case "":
		return def, nil
	case "1", "true", "yes", "on":
		return true, nil
	case "0", "false", "no", "off":
		return false, nil
	}
	return false, fmt.Errorf("invalid %s %q: want true or false", key, s)
}

// plainText checks a text of the pages: one line, at most maxRunes characters.
func plainText(key, v string, maxRunes int) (string, error) {
	if strings.IndexFunc(v, unicode.IsControl) >= 0 {
		return "", fmt.Errorf("invalid %s: one line of text, no control characters", key)
	}
	if n := utf8.RuneCountInString(v); n > maxRunes {
		return "", fmt.Errorf("%s is too long (%d characters, at most %d)", key, n, maxRunes)
	}
	return v, nil
}

// intInRange reads an integer variable with a default and inclusive bounds.
func intInRange(e *env, key string, def, lo, hi int) (int, error) {
	v := e.get(key)
	if v == "" {
		return def, nil
	}
	n, err := strconv.Atoi(v)
	if err != nil || n < lo || n > hi {
		return 0, fmt.Errorf("invalid %s %q: want an integer %d..%d", key, v, lo, hi)
	}
	return n, nil
}

// listenAddr reads a listen address and turns the wildcard forms (":9090", "0.0.0.0:9090") into
// "[::]:9090": an IPv6-only network (some clusters are) needs it, and Go makes "[::]" a dual-stack socket anyway.
func listenAddr(e *env, key, def string) (string, error) {
	raw := orDefault(e.get(key), def)
	host, port, err := net.SplitHostPort(raw)
	if err != nil {
		return "", fmt.Errorf("invalid %s %q: want host:port, e.g. :9090", key, raw)
	}
	if n, err := strconv.Atoi(port); err != nil || n < 1 || n > 65535 {
		return "", fmt.Errorf("invalid %s %q: the port must be 1..65535", key, raw)
	}
	if host == "" || host == "0.0.0.0" {
		host = "::"
	}
	return net.JoinHostPort(host, port), nil
}

// devListen keeps a server without login (HZ_AUTH=off: every call is the dev user, an administrator) on
// this machine. Its site must be this machine (PUBLIC_BASE_URL on localhost or a loopback address): one that
// people open from elsewhere — behind Caddy, say — would make every visitor an administrator. Then a
// wildcard address (:9090, [::]:9090, 0.0.0.0:9090) becomes localhost and any other non-loopback address is
// refused, unless the process runs in a container, where it must listen on the wildcard for its published
// ports to work (and the published ports are what to bind to 127.0.0.1). HZ_DEV_LISTEN_ANY=1 overrides
// both: the developer knows who reaches it.
func (cfg *Config) devListen() error {
	explicit := parseBoolDefault(os.Getenv("HZ_DEV_LISTEN_ANY"), false)
	if !explicit && !loopbackSite(cfg.PublicBaseURL) {
		return fmt.Errorf("HZ_AUTH=off with PUBLIC_BASE_URL %q: a server without login makes every caller an "+
			"administrator, so it is for development on this machine only (PUBLIC_BASE_URL on localhost); a server "+
			"people use needs HZ_AUTH=local or oidc. HZ_DEV_LISTEN_ANY=1 overrides", cfg.PublicBaseURL)
	}
	anywhere := explicit || inContainer()
	for _, a := range []struct {
		key  string
		addr *string
	}{{"GRPC_ADDR", &cfg.GRPCAddr}, {"HTTP_ADDR", &cfg.HTTPAddr}} {
		host, port, err := net.SplitHostPort(*a.addr)
		if err != nil {
			return fmt.Errorf("invalid %s %q: %v", a.key, *a.addr, err)
		}
		switch {
		case isLoopbackHost(host):
		case anywhere:
			cfg.DevListenAny = true
		case host == "" || host == "::" || host == "0.0.0.0":
			*a.addr = net.JoinHostPort("localhost", port)
		default:
			return fmt.Errorf("%s %q with HZ_AUTH=off: a server without login makes every caller an administrator, "+
				"so it listens on this machine only (localhost:%s); HZ_DEV_LISTEN_ANY=1 overrides", a.key, *a.addr, port)
		}
	}
	return nil
}

func isLoopbackHost(host string) bool {
	if strings.EqualFold(host, "localhost") {
		return true
	}
	ip := net.ParseIP(host)
	return ip != nil && ip.IsLoopback()
}

// loopbackSite reports a site on this machine: localhost (or a name under .localhost, RFC 6761) or a
// loopback address.
func loopbackSite(base string) bool {
	u, err := url.Parse(base)
	if err != nil {
		return false
	}
	host := strings.ToLower(strings.TrimSuffix(u.Hostname(), "."))
	return isLoopbackHost(host) || strings.HasSuffix(host, ".localhost")
}

// inContainer reports a Docker or Podman container (their marker files).
var inContainer = func() bool {
	for _, f := range []string{"/.dockerenv", "/run/.containerenv"} {
		if _, err := os.Stat(f); err == nil {
			return true
		}
	}
	return false
}

// parsePublicBaseURL checks PUBLIC_BASE_URL is an absolute http(s) URL and drops a trailing slash.
func parsePublicBaseURL(raw string) (string, error) {
	raw = strings.TrimRight(strings.TrimSpace(raw), "/")
	if err := checkHTTPURL("PUBLIC_BASE_URL", raw); err != nil {
		return "", err
	}
	u, _ := url.Parse(raw)
	if u.RawQuery != "" || u.Fragment != "" || u.User != nil {
		return "", fmt.Errorf("invalid PUBLIC_BASE_URL %q: no query, fragment or login, just the site", raw)
	}
	return raw, nil
}

func checkHTTPURL(key, raw string) error {
	u, err := url.Parse(raw)
	if err != nil || (u.Scheme != "https" && u.Scheme != "http") || u.Host == "" {
		return fmt.Errorf("invalid %s %q: want an absolute http(s) URL", key, raw)
	}
	return nil
}

var appleTeamIDRE = regexp.MustCompile(`^[A-Z0-9]{10}$`)

// parseInstallURL validates a link of the page /beta: https only; empty is allowed.
func parseInstallURL(name, raw string) (string, error) {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return "", nil
	}
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != "https" || u.Host == "" || u.User != nil {
		return "", fmt.Errorf("invalid %s %q: want an https:// link", name, raw)
	}
	return u.String(), nil
}

// parseAppleTeamID validates the 10-character Apple Developer Team ID; empty is allowed (no Universal Links yet).
func parseAppleTeamID(raw string) (string, error) {
	v := strings.ToUpper(strings.TrimSpace(raw))
	if v == "" {
		return "", nil
	}
	if !appleTeamIDRE.MatchString(v) {
		return "", fmt.Errorf("invalid APPLE_TEAM_ID %q: want the 10-character Team ID, e.g. ABCDE12345", raw)
	}
	return v, nil
}

// parseCertFingerprints reads ANDROID_CERT_SHA256: one or more SHA-256 signing-certificate fingerprints,
// separated by commas or spaces, with or without colons. They come back in the colon form assetlinks.json uses.
func parseCertFingerprints(raw string) ([]string, error) {
	var out []string
	for _, f := range strings.FieldsFunc(raw, func(r rune) bool { return r == ',' || r == ' ' || r == '\n' || r == '\t' }) {
		hexed := strings.ToUpper(strings.ReplaceAll(f, ":", ""))
		b, err := hex.DecodeString(hexed)
		if err != nil || len(b) != 32 {
			return nil, fmt.Errorf("invalid ANDROID_CERT_SHA256 entry %q: want 32 bytes of hex (AB:CD:…, 64 digits)", f)
		}
		parts := make([]string, len(b))
		for i, x := range b {
			parts[i] = fmt.Sprintf("%02X", x)
		}
		colon := strings.Join(parts, ":")
		if !slices.Contains(out, colon) {
			out = append(out, colon)
		}
	}
	return out, nil
}

var botUsernameRE = regexp.MustCompile(`^[A-Za-z0-9_]{1,64}$`)

// parseBotUsername accepts "name", "@name" or a t.me link and returns the bare username.
func parseBotUsername(raw string) (string, error) {
	v := strings.TrimSpace(raw)
	for _, p := range []string{"https://t.me/", "http://t.me/", "t.me/"} {
		v = strings.TrimPrefix(v, p)
	}
	v = strings.TrimSuffix(strings.TrimPrefix(v, "@"), "/")
	if v == "" {
		return "", nil
	}
	if !botUsernameRE.MatchString(v) {
		return "", fmt.Errorf("invalid TELEGRAM_BOT_USERNAME %q: want the bot's username, e.g. hvatit_bot", raw)
	}
	return v, nil
}

// IsAdmin reports whether the given Telegram user_id is a seed admin (always
// allowed + can approve newcomers). Empty admin list => nobody can approve,
// i.e. a fully locked bot.
func (c *Config) IsAdmin(userID int64) bool {
	for _, id := range c.TelegramAdminUsers {
		if id == userID {
			return true
		}
	}
	return false
}

func parseLogLevel(s string) slog.Level {
	switch strings.ToLower(strings.TrimSpace(s)) {
	case "debug":
		return slog.LevelDebug
	case "warn", "warning":
		return slog.LevelWarn
	case "error":
		return slog.LevelError
	default:
		return slog.LevelInfo
	}
}
