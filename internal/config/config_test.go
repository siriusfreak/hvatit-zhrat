package config

import (
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

// allVars is every variable the package reads, new names and old: baseEnv blanks them, so a developer's own
// environment cannot leak into a test.
var allVars = []string{
	"TELEGRAM_TOKEN", "TELEGRAM_ADMIN_USERS", "TELEGRAM_ALLOWED_USERS", "DATABASE_URL", "MAX_TOOL_CALLS", "LOG_LEVEL",
	"LLM_PROVIDER", "ANTHROPIC_API_KEY", "CLAUDE_MODEL", "CLAUDE_FAST_MODEL", "CLAUDE_VISION_MODEL", "CLAUDE_EFFORT",
	"OPENAI_API_KEY", "OPENAI_BASE_URL", "OPENAI_MODEL", "OPENAI_FAST_MODEL", "OPENAI_VISION_BASE_URL", "OPENAI_VISION_MODEL",
	"OPENAI_REASONING_EFFORT", "NEBIUS_API_KEY", "NEBIUS_BASE_URL", "NEBIUS_MODEL", "NEBIUS_FAST_MODEL", "NEBIUS_REASONING_EFFORT",
	"NEBIUS_VISION_BASE_URL", "NEBIUS_VISION_MODEL", "TAVILY_API_KEY", "WHISPER_BASE_URL", "WHISPER_MODEL", "WHISPER_LANGUAGE",
	"WHISPER_API_KEY", "STORAGE_BACKEND", "STORAGE_DIR", "S3_ENDPOINT", "S3_ACCESS_KEY", "S3_SECRET_KEY", "S3_BUCKET", "S3_REGION",
	"S3_USE_SSL", "S3_INSECURE_TLS", "MINIO_ENDPOINT", "MINIO_ACCESS_KEY", "MINIO_SECRET_KEY", "MINIO_BUCKET", "MINIO_REGION",
	"MINIO_USE_SSL", "MINIO_INSECURE_TLS", "PUBLIC_BASE_URL", "INSTANCE_NAME", "SITE_OPERATOR_NAME", "SUPPORT_CONTACT",
	"DATA_LOCATION", "PAGES_DIR", "OFF_USER_AGENT", "GRPC_ADDR", "HTTP_ADDR", "HZ_AUTH", "HZ_DEV_USER_ID", "HZ_DEV_LISTEN_ANY",
	"OIDC_ISSUER", "OIDC_CLIENT_ID", "OIDC_JWKS_URL", "OIDC_AUDIENCE", "OIDC_ROLES_CLAIM", "OIDC_REQUIRE_AZP", "OIDC_SCOPES",
	"OIDC_APPROVE_ROLE", "OIDC_ADMIN_ROLE", "DRAFT_WORKERS", "AUTO_DRAFTS_PER_DAY", "HZ_FAKE_AGENT", "HZ_REFLECTION",
	"APPLE_TEAM_ID", "IOS_APP_URL", "ANDROID_APP_URL", "ANDROID_TESTERS_URL", "ANDROID_CERT_SHA256", "TELEGRAM_BOT_USERNAME", "OPENAI_PROVIDER_NAME", "OPENAI_SELF_HOSTED",
	"WHISPER_SELF_HOSTED", "LOG_RETENTION", "BACKUP_RETENTION", "TRUSTED_PROXIES", "FEEDBACK_RETENTION_DAYS",
}

// baseEnv blanks every variable and sets what Load always needs: the bot's token and a photo directory.
func baseEnv(t *testing.T) {
	t.Helper()
	for _, k := range allVars {
		t.Setenv(k, "")
	}
	t.Setenv("TELEGRAM_TOKEN", "tg")
	t.Setenv("STORAGE_DIR", filepath.Join(t.TempDir(), "photos"))
}

// apiEnv is baseEnv plus what LoadAPI needs on top: the site and a login.
func apiEnv(t *testing.T) {
	t.Helper()
	baseEnv(t)
	t.Setenv("PUBLIC_BASE_URL", "https://food.example.org")
	t.Setenv("OIDC_ISSUER", "https://id.example.org/realms/main")
}

func TestLoadOpenAICompatible(t *testing.T) {
	baseEnv(t)
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "no AI model") {
		t.Fatalf("without any model: %v", err)
	}

	t.Setenv("OPENAI_MODEL", "gpt-x")
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "OPENAI_API_KEY") {
		t.Fatalf("api.openai.com without a key: %v", err)
	}
	t.Setenv("OPENAI_API_KEY", "sk-test")
	t.Setenv("CLAUDE_EFFORT", "turbo") // irrelevant without Claude
	cfg, err := Load()
	if err != nil {
		t.Fatal(err)
	}
	if cfg.UseClaude() || cfg.LLMProvider != LLMOpenAI || cfg.OpenAIBaseURL != DefaultOpenAIBaseURL ||
		cfg.OpenAIVisionBaseURL != DefaultOpenAIBaseURL || cfg.OpenAIVisionModel != "gpt-x" || cfg.OpenAIReasoningEffort != "low" ||
		cfg.OpenAIFastModel != "" || len(cfg.Deprecated) != 0 {
		t.Fatalf("OpenAI defaults: %+v", cfg)
	}

	// A server of one's own (Ollama, vLLM) needs no key.
	t.Setenv("OPENAI_API_KEY", "")
	t.Setenv("OPENAI_BASE_URL", "http://ollama:11434/v1/")
	t.Setenv("OPENAI_VISION_MODEL", "llava")
	t.Setenv("OPENAI_REASONING_EFFORT", "off")
	if cfg, err = Load(); err != nil || cfg.OpenAIBaseURL != "http://ollama:11434/v1" || cfg.OpenAIVisionBaseURL != cfg.OpenAIBaseURL ||
		cfg.OpenAIVisionModel != "llava" || cfg.OpenAIReasoningEffort != "" {
		t.Fatalf("own server: %+v %v", cfg, err)
	}
	t.Setenv("OPENAI_BASE_URL", "ollama:11434")
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "OPENAI_BASE_URL") {
		t.Fatalf("a base URL without a scheme: %v", err)
	}
}

func TestLoadClaude(t *testing.T) {
	baseEnv(t)
	t.Setenv("ANTHROPIC_API_KEY", " sk-ant-test\n")
	cfg, err := Load()
	if err != nil {
		t.Fatalf("no OpenAI settings are needed on Claude: %v", err)
	}
	if !cfg.UseClaude() || cfg.LLMProvider != LLMAnthropic || cfg.AnthropicAPIKey != "sk-ant-test" {
		t.Fatalf("Claude expected, key trimmed: %q", cfg.AnthropicAPIKey)
	}
	if cfg.ClaudeModel != "claude-sonnet-5-5" || cfg.ClaudeFastModel != "claude-haiku-5-5" ||
		cfg.ClaudeVisionModel != "claude-sonnet-5-5" || cfg.ClaudeEffort != "low" {
		t.Fatalf("defaults: %q %q %q %q", cfg.ClaudeModel, cfg.ClaudeFastModel, cfg.ClaudeVisionModel, cfg.ClaudeEffort)
	}

	t.Setenv("CLAUDE_MODEL", "claude-opus-5-5")
	t.Setenv("CLAUDE_FAST_MODEL", "claude-sonnet-5-5")
	t.Setenv("CLAUDE_VISION_MODEL", "claude-opus-5-5")
	t.Setenv("CLAUDE_EFFORT", " XHigh ")
	cfg, err = Load()
	if err != nil {
		t.Fatal(err)
	}
	if cfg.ClaudeModel != "claude-opus-5-5" || cfg.ClaudeFastModel != "claude-sonnet-5-5" ||
		cfg.ClaudeVisionModel != "claude-opus-5-5" || cfg.ClaudeEffort != "xhigh" {
		t.Fatalf("overrides: %q %q %q %q", cfg.ClaudeModel, cfg.ClaudeFastModel, cfg.ClaudeVisionModel, cfg.ClaudeEffort)
	}

	for _, bad := range []string{"turbo", "none", "off"} {
		t.Setenv("CLAUDE_EFFORT", bad)
		if _, err := Load(); err == nil || !strings.Contains(err.Error(), "CLAUDE_EFFORT") {
			t.Errorf("CLAUDE_EFFORT=%s: %v", bad, err)
		}
	}
}

func TestLoadLLMProvider(t *testing.T) {
	baseEnv(t)
	t.Setenv("ANTHROPIC_API_KEY", "sk-ant")
	t.Setenv("OPENAI_MODEL", "m")
	t.Setenv("OPENAI_BASE_URL", "https://llm.example.org/v1")

	// Explicit wins over the key: an operator may keep a Claude key around and run elsewhere.
	t.Setenv("LLM_PROVIDER", "OpenAI")
	if cfg, err := Load(); err != nil || cfg.LLMProvider != LLMOpenAI || cfg.UseClaude() {
		t.Fatalf("LLM_PROVIDER=openai: %+v %v", cfg, err)
	}
	t.Setenv("LLM_PROVIDER", "anthropic")
	if cfg, err := Load(); err != nil || !cfg.UseClaude() {
		t.Fatalf("LLM_PROVIDER=anthropic: %+v %v", cfg, err)
	}
	t.Setenv("ANTHROPIC_API_KEY", "")
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "ANTHROPIC_API_KEY") {
		t.Fatalf("anthropic without its key: %v", err)
	}
	t.Setenv("LLM_PROVIDER", "tokenfactory")
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "LLM_PROVIDER") {
		t.Fatalf("unknown provider: %v", err)
	}
}

// The deployment from before the neutral names keeps working: NEBIUS_* and MINIO_* are read for OPENAI_*
// and S3_*, and each old name in use is reported once, for the startup log.
func TestLoadOldNames(t *testing.T) {
	baseEnv(t)
	t.Setenv("STORAGE_DIR", "")
	for k, v := range map[string]string{
		"NEBIUS_API_KEY": "nb", "NEBIUS_BASE_URL": "https://api.tokenfactory.example/v1/", "NEBIUS_MODEL": "deepseek-ai/DeepSeek-V4-Pro",
		"NEBIUS_FAST_MODEL": "deepseek-ai/DeepSeek-V4-Flash", "NEBIUS_REASONING_EFFORT": "medium",
		"NEBIUS_VISION_BASE_URL": "https://vision.tokenfactory.example/v1", "NEBIUS_VISION_MODEL": "moonshotai/Kimi-K3",
		"MINIO_ENDPOINT": "minio.example.org:443", "MINIO_ACCESS_KEY": "ak", "MINIO_SECRET_KEY": "sk", "MINIO_BUCKET": "photos",
		"MINIO_REGION": "eu-central-1", "MINIO_USE_SSL": "true", "MINIO_INSECURE_TLS": "true",
	} {
		t.Setenv(k, v)
	}
	cfg, err := Load()
	if err != nil {
		t.Fatal(err)
	}
	if cfg.LLMProvider != LLMOpenAI || cfg.OpenAIAPIKey != "nb" || cfg.OpenAIBaseURL != "https://api.tokenfactory.example/v1" ||
		cfg.OpenAIModel != "deepseek-ai/DeepSeek-V4-Pro" || cfg.OpenAIFastModel != "deepseek-ai/DeepSeek-V4-Flash" ||
		cfg.OpenAIReasoningEffort != "medium" || cfg.OpenAIVisionBaseURL != "https://vision.tokenfactory.example/v1" ||
		cfg.OpenAIVisionModel != "moonshotai/Kimi-K3" {
		t.Fatalf("NEBIUS_* as OPENAI_*: %+v", cfg)
	}
	if cfg.StorageBackend != StorageS3 || cfg.S3Endpoint != "minio.example.org:443" || cfg.S3AccessKey != "ak" ||
		cfg.S3SecretKey != "sk" || cfg.S3Bucket != "photos" || cfg.S3Region != "eu-central-1" || !cfg.S3UseSSL || !cfg.S3InsecureTLS {
		t.Fatalf("MINIO_* as S3_*: %+v", cfg)
	}
	names := cfg.DeprecatedNames()
	for _, want := range []string{"NEBIUS_API_KEY → OPENAI_API_KEY", "NEBIUS_VISION_MODEL → OPENAI_VISION_MODEL",
		"MINIO_ENDPOINT → S3_ENDPOINT", "MINIO_INSECURE_TLS → S3_INSECURE_TLS"} {
		if !strings.Contains(names, want) {
			t.Errorf("deprecations %q lack %q", names, want)
		}
	}
	if len(cfg.Deprecated) != 14 {
		t.Errorf("%d deprecations, want one per old name: %s", len(cfg.Deprecated), names)
	}

	// Both names: the new one wins and the old one is reported as ignored.
	t.Setenv("OPENAI_MODEL", "new-model")
	t.Setenv("S3_BUCKET", "photos") // the same value: just a reminder to drop the old name
	cfg, err = Load()
	if err != nil || cfg.OpenAIModel != "new-model" || cfg.S3Bucket != "photos" {
		t.Fatalf("new names win: %+v %v", cfg, err)
	}
	var ignored, same bool
	for _, d := range cfg.Deprecated {
		ignored = ignored || (d.Old == "NEBIUS_MODEL" && d.Ignored)
		same = same || (d.Old == "MINIO_BUCKET" && !d.Ignored)
	}
	if !ignored || !same || !strings.Contains(cfg.DeprecatedNames(), "NEBIUS_MODEL (ignored: OPENAI_MODEL is set)") {
		t.Fatalf("ignored old names: %s", cfg.DeprecatedNames())
	}
}

func TestLoadStorage(t *testing.T) {
	baseEnv(t)
	dir := os.Getenv("STORAGE_DIR")
	t.Setenv("ANTHROPIC_API_KEY", "sk-ant")
	cfg, err := Load()
	if err != nil || cfg.StorageBackend != StorageFS || cfg.StorageDir != dir {
		t.Fatalf("only STORAGE_DIR: fs: %+v %v", cfg, err)
	}
	t.Setenv("STORAGE_DIR", "relative/photos")
	if cfg, err := Load(); err != nil || !filepath.IsAbs(cfg.StorageDir) || !strings.HasSuffix(cfg.StorageDir, filepath.Join("relative", "photos")) {
		t.Fatalf("a relative directory becomes absolute: %q %v", cfg.StorageDir, err)
	}
	t.Setenv("STORAGE_DIR", "/")
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "STORAGE_DIR") {
		t.Fatalf("the filesystem root: %v", err)
	}
	t.Setenv("STORAGE_DIR", "")
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "photo storage is not configured") {
		t.Fatalf("no storage: %v", err)
	}
	t.Setenv("STORAGE_BACKEND", "fs")
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "STORAGE_DIR") {
		t.Fatalf("fs without a directory: %v", err)
	}

	t.Setenv("STORAGE_BACKEND", "s3")
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "S3_ENDPOINT, S3_ACCESS_KEY, S3_SECRET_KEY") {
		t.Fatalf("s3 without settings: %v", err)
	}
	t.Setenv("S3_ENDPOINT", "http://garage.local:3900")
	t.Setenv("S3_ACCESS_KEY", "a")
	t.Setenv("S3_SECRET_KEY", "s")
	cfg, err = Load()
	if err != nil || cfg.S3Endpoint != "garage.local:3900" || cfg.S3UseSSL || cfg.S3Bucket != DefaultS3Bucket || cfg.S3Region != DefaultS3Region {
		t.Fatalf("an http:// endpoint: %+v %v", cfg, err)
	}
	t.Setenv("S3_USE_SSL", "true")
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "contradicts") {
		t.Fatalf("S3_USE_SSL against the scheme: %v", err)
	}
	t.Setenv("S3_USE_SSL", "")
	t.Setenv("S3_ENDPOINT", "https://s3.example.org/bucket")
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "S3_ENDPOINT") {
		t.Fatalf("an endpoint with a path: %v", err)
	}
	t.Setenv("S3_ENDPOINT", "s3.example.org")
	if cfg, err := Load(); err != nil || !cfg.S3UseSSL || cfg.S3Endpoint != "s3.example.org" {
		t.Fatalf("host only: TLS by default: %+v %v", cfg, err)
	}
	t.Setenv("STORAGE_BACKEND", "disk")
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "STORAGE_BACKEND") {
		t.Fatalf("unknown backend: %v", err)
	}
}

func TestLoadSiteTexts(t *testing.T) {
	apiEnv(t)
	t.Setenv("ANTHROPIC_API_KEY", "sk-ant")
	cfg, err := LoadAPI()
	if err != nil {
		t.Fatal(err)
	}
	if cfg.InstanceName != DefaultInstanceName || cfg.SiteOperatorName != "" || cfg.SupportContact != "" || cfg.DataLocation != "" ||
		cfg.PagesDir != "" || cfg.OFFUserAgent != "" || cfg.LogRetention != "" || cfg.BackupRetention != "" {
		t.Fatalf("site defaults: %+v", cfg)
	}
	pages := t.TempDir()
	t.Setenv("INSTANCE_NAME", " Семейный дневник Ивановых ")
	t.Setenv("SITE_OPERATOR_NAME", "Иван Иванов")
	t.Setenv("SUPPORT_CONTACT", "food@example.org")
	t.Setenv("DATA_LOCATION", "Германия")
	t.Setenv("PAGES_DIR", pages)
	t.Setenv("OFF_USER_AGENT", "ivanov-food/1.0 (food@example.org)")
	t.Setenv("LOG_RETENTION", "30 дней")
	t.Setenv("BACKUP_RETENTION", "до 6 месяцев")
	if cfg.FeedbackRetentionDays != 180 {
		t.Fatalf("reports are kept 180 days by default: %d", cfg.FeedbackRetentionDays)
	}
	t.Setenv("FEEDBACK_RETENTION_DAYS", "0")
	cfg, err = LoadAPI()
	if err != nil {
		t.Fatal(err)
	}
	if cfg.InstanceName != "Семейный дневник Ивановых" || cfg.SiteOperatorName != "Иван Иванов" || cfg.SupportContact != "food@example.org" ||
		cfg.DataLocation != "Германия" || cfg.PagesDir != pages || cfg.OFFUserAgent != "ivanov-food/1.0 (food@example.org)" ||
		cfg.LogRetention != "30 дней" || cfg.BackupRetention != "до 6 месяцев" || cfg.FeedbackRetentionDays != 0 {
		t.Fatalf("site texts: %+v", cfg)
	}
	// The bot serves no pages: it neither reads nor checks PAGES_DIR.
	t.Setenv("PAGES_DIR", filepath.Join(pages, "missing"))
	if cfg, err := Load(); err != nil || cfg.PagesDir != "" {
		t.Fatalf("the bot and PAGES_DIR: %+v %v", cfg, err)
	}
	t.Setenv("PAGES_DIR", pages)
	for key, bad := range map[string]string{
		"INSTANCE_NAME": strings.Repeat("я", 65), "SITE_OPERATOR_NAME": "a\nb", "SUPPORT_CONTACT": strings.Repeat("x", 201),
		"DATA_LOCATION": "\x07", "PAGES_DIR": filepath.Join(pages, "missing"), "OFF_USER_AGENT": "приложение/1.0",
		"FEEDBACK_RETENTION_DAYS": "-1",
	} {
		t.Run(key, func(t *testing.T) {
			t.Setenv(key, bad)
			if _, err := LoadAPI(); err == nil || !strings.Contains(err.Error(), key) {
				t.Errorf("%s=%q: %v", key, bad, err)
			}
		})
	}
}

func TestLoadInvite(t *testing.T) {
	baseEnv(t)
	if _, err := LoadInvite(); err == nil || !strings.Contains(err.Error(), "DATABASE_URL") {
		t.Fatalf("no database: %v", err)
	}
	t.Setenv("DATABASE_URL", "postgres://x@db/foodbot")
	if _, err := LoadInvite(); err == nil || !strings.Contains(err.Error(), "PUBLIC_BASE_URL") {
		t.Fatalf("no site: %v", err)
	}
	t.Setenv("PUBLIC_BASE_URL", "https://food.example.org/")
	cfg, err := LoadInvite()
	if err != nil || cfg.PublicBaseURL != "https://food.example.org" || cfg.AuthMode != "" {
		t.Fatalf("invite config: %+v %v", cfg, err)
	}
	t.Setenv("HZ_AUTH", "LOCAL")
	if cfg, err := LoadInvite(); err != nil || cfg.AuthMode != AuthLocal {
		t.Fatalf("HZ_AUTH read: %+v %v", cfg, err)
	}
	t.Setenv("HZ_AUTH", "magic")
	if _, err := LoadInvite(); err == nil || !strings.Contains(err.Error(), "HZ_AUTH") {
		t.Fatalf("bad HZ_AUTH: %v", err)
	}
}

// `foodbot sessions` needs the database only.
func TestLoadSessions(t *testing.T) {
	baseEnv(t)
	if _, err := LoadSessions(); err == nil || !strings.Contains(err.Error(), "DATABASE_URL") {
		t.Fatalf("no database: %v", err)
	}
	t.Setenv("DATABASE_URL", "postgres://x@db/foodbot")
	if cfg, err := LoadSessions(); err != nil || cfg.DatabaseURL != "postgres://x@db/foodbot" || cfg.PublicBaseURL != "" {
		t.Fatalf("sessions config: %+v %v", cfg, err)
	}
	t.Setenv("HZ_AUTH", "local")
	if cfg, err := LoadSessions(); err != nil || cfg.AuthMode != AuthLocal {
		t.Fatalf("HZ_AUTH read: %+v %v", cfg, err)
	}
}

func TestParseHelpers(t *testing.T) {
	if !slices.Equal(DefaultOIDCScopes, []string{"openid", "profile", "email", "offline_access"}) {
		t.Fatal(DefaultOIDCScopes)
	}
	for in, want := range map[string]bool{"": true, "yes": true, "0": false, "OFF": false} {
		if got, err := parseBool("X", in, true); err != nil || got != want {
			t.Errorf("parseBool(%q) = %v %v", in, got, err)
		}
	}
	if _, err := parseBool("X", "maybe", true); err == nil {
		t.Error("parseBool accepts nonsense")
	}
}
