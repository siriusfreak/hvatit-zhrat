package config

import (
	"slices"
	"strings"
	"testing"
)

// The bot keeps needing its token; the site is optional for it (its /app is off without one).
func TestLoadBot(t *testing.T) {
	baseEnv(t)
	t.Setenv("ANTHROPIC_API_KEY", "sk-ant")
	cfg, err := Load()
	if err != nil {
		t.Fatal(err)
	}
	if cfg.Mode != ModeBot || cfg.PublicBaseURL != "" {
		t.Fatalf("bot defaults: mode=%v base=%q", cfg.Mode, cfg.PublicBaseURL)
	}
	if cfg.GRPCAddr != "" || cfg.AuthEnabled || cfg.AuthMode != "" {
		t.Fatalf("the bot must not read the API settings: %+v", cfg)
	}

	t.Setenv("PUBLIC_BASE_URL", "https://food.example.org/")
	if cfg, err = Load(); err != nil || cfg.PublicBaseURL != "https://food.example.org" {
		t.Fatalf("trailing slash dropped: %q %v", cfg.PublicBaseURL, err)
	}
	for _, bad := range []string{"food.example.org", "ftp://x.org", "https://", "https://x.org/?a=1", "https://u:p@x.org"} {
		t.Setenv("PUBLIC_BASE_URL", bad)
		if _, err := Load(); err == nil || !strings.Contains(err.Error(), "PUBLIC_BASE_URL") {
			t.Errorf("PUBLIC_BASE_URL=%q accepted: %v", bad, err)
		}
	}

	t.Setenv("PUBLIC_BASE_URL", "")
	t.Setenv("TELEGRAM_TOKEN", "")
	if _, err := Load(); err == nil || !strings.Contains(err.Error(), "TELEGRAM_TOKEN") {
		t.Fatalf("the bot without a token: %v", err)
	}
}

func TestLoadAPIDefaults(t *testing.T) {
	apiEnv(t)
	t.Setenv("TELEGRAM_TOKEN", "") // optional in the API
	t.Setenv("ANTHROPIC_API_KEY", "sk-ant-test")
	cfg, err := LoadAPI()
	if err != nil {
		t.Fatalf("LoadAPI without TELEGRAM_TOKEN: %v", err)
	}
	if cfg.Mode != ModeAPI || cfg.TelegramToken != "" {
		t.Fatalf("mode %v token %q", cfg.Mode, cfg.TelegramToken)
	}
	if cfg.GRPCAddr != "[::]:9090" || cfg.HTTPAddr != "[::]:8080" {
		t.Errorf("listen on [::] (IPv6-only networks): grpc=%q http=%q", cfg.GRPCAddr, cfg.HTTPAddr)
	}
	if !cfg.AuthEnabled || cfg.AuthMode != AuthOIDC || cfg.DevUserID != -1 {
		t.Errorf("auth defaults: mode=%q enabled=%v dev=%d", cfg.AuthMode, cfg.AuthEnabled, cfg.DevUserID)
	}
	if cfg.OIDCIssuer != "https://id.example.org/realms/main" || cfg.OIDCClientID != "hvatit" || cfg.OIDCJWKSURL != "" ||
		cfg.OIDCAudience != "hvatit" || cfg.OIDCRolesClaim != "realm_access.roles" || !cfg.OIDCRequireAZP ||
		!slices.Equal(cfg.OIDCScopes, DefaultOIDCScopes) {
		t.Errorf("oidc defaults (JWKS from the discovery document): %+v", cfg)
	}
	if cfg.OIDCApproveRole != "hvatit" || cfg.OIDCAdminRole != "hvatit-admin" {
		t.Errorf("roles: %q %q", cfg.OIDCApproveRole, cfg.OIDCAdminRole)
	}
	if cfg.DraftWorkers != 2 || cfg.AutoDraftsPerDay != 40 || cfg.FakeAgent || cfg.Reflection {
		t.Errorf("draft defaults: %+v", cfg)
	}
	if cfg.PublicBaseURL != "https://food.example.org" || cfg.AppleTeamID != "" || len(cfg.AndroidCertSHA256) != 0 ||
		cfg.TelegramBotUsername != "" {
		t.Errorf("site defaults: %+v", cfg)
	}
}

// Nothing of one installation is a default any more: the API names its site and its login provider itself,
// and is told so clearly at the start.
func TestLoadAPIRequiresSiteAndIssuer(t *testing.T) {
	apiEnv(t)
	t.Setenv("ANTHROPIC_API_KEY", "sk-ant")
	t.Setenv("PUBLIC_BASE_URL", "")
	if _, err := LoadAPI(); err == nil || !strings.Contains(err.Error(), "PUBLIC_BASE_URL is required") {
		t.Fatalf("no site: %v", err)
	}
	t.Setenv("PUBLIC_BASE_URL", "https://food.example.org")
	t.Setenv("OIDC_ISSUER", "")
	if _, err := LoadAPI(); err == nil || !strings.Contains(err.Error(), "OIDC_ISSUER is required") || !strings.Contains(err.Error(), "HZ_AUTH=local") {
		t.Fatalf("oidc without an issuer: %v", err)
	}
	// Invites and development need no provider (development: on this machine).
	for mode, site := range map[string]string{"local": "https://food.example.org", "off": "http://localhost:8080"} {
		t.Setenv("HZ_AUTH", mode)
		t.Setenv("PUBLIC_BASE_URL", site)
		if cfg, err := LoadAPI(); err != nil || string(cfg.AuthMode) != mode || cfg.OIDCIssuer != "" {
			t.Errorf("HZ_AUTH=%s without an issuer: %+v %v", mode, cfg, err)
		}
	}
}

func TestLoadAPILocalAuth(t *testing.T) {
	apiEnv(t)
	t.Setenv("ANTHROPIC_API_KEY", "sk-ant")
	t.Setenv("HZ_AUTH", "Local")
	t.Setenv("GRPC_ADDR", ":19090")
	cfg, err := LoadAPI()
	if err != nil {
		t.Fatal(err)
	}
	// Local invites are a real login: the server listens beyond this machine, as with OIDC.
	if cfg.AuthMode != AuthLocal || !cfg.AuthEnabled || cfg.GRPCAddr != "[::]:19090" || cfg.DevListenAny {
		t.Fatalf("local: %+v", cfg)
	}
}

func TestLoadAPIOIDCOptions(t *testing.T) {
	apiEnv(t)
	t.Setenv("ANTHROPIC_API_KEY", "sk-ant")
	t.Setenv("OIDC_ISSUER", " https://auth.example.org/application/o/hvatit/ ") // Authentik's issuers end with a slash
	t.Setenv("OIDC_CLIENT_ID", "food")
	t.Setenv("OIDC_AUDIENCE", "food-api")
	t.Setenv("OIDC_ROLES_CLAIM", "groups")
	t.Setenv("OIDC_REQUIRE_AZP", "false")
	t.Setenv("OIDC_SCOPES", "openid profile,email  groups openid")
	t.Setenv("OIDC_APPROVE_ROLE", "food-user")
	t.Setenv("OIDC_ADMIN_ROLE", "food-admin")
	t.Setenv("OIDC_JWKS_URL", "http://authentik.auth.svc.cluster.local/application/o/hvatit/jwks/")
	cfg, err := LoadAPI()
	if err != nil {
		t.Fatal(err)
	}
	if cfg.OIDCIssuer != "https://auth.example.org/application/o/hvatit/" {
		t.Errorf("the issuer is kept exactly (the app compares it with the provider's): %q", cfg.OIDCIssuer)
	}
	if cfg.OIDCClientID != "food" || cfg.OIDCAudience != "food-api" || cfg.OIDCRolesClaim != "groups" || cfg.OIDCRequireAZP ||
		!slices.Equal(cfg.OIDCScopes, []string{"openid", "profile", "email", "groups"}) ||
		!strings.HasPrefix(cfg.OIDCJWKSURL, "http://authentik.auth.svc") {
		t.Errorf("oidc options: %+v", cfg)
	}
	if cfg.OIDCApproveRole != "food-user" || cfg.OIDCAdminRole != "food-admin" {
		t.Errorf("roles: %q %q", cfg.OIDCApproveRole, cfg.OIDCAdminRole)
	}

	for key, bad := range map[string]string{
		"OIDC_ROLES_CLAIM": "realm_access..roles", "OIDC_REQUIRE_AZP": "perhaps", "OIDC_SCOPES": "profile email",
		"OIDC_ISSUER": "https://id.example.org/realms/x?a=b", "OIDC_JWKS_URL": "/certs",
	} {
		t.Run(key, func(t *testing.T) {
			t.Setenv(key, bad)
			if _, err := LoadAPI(); err == nil || !strings.Contains(err.Error(), key) {
				t.Errorf("%s=%q: %v", key, bad, err)
			}
		})
	}
}

func TestLoadAPIOverrides(t *testing.T) {
	apiEnv(t)
	t.Setenv("ANTHROPIC_API_KEY", "sk-ant")
	t.Setenv("GRPC_ADDR", "0.0.0.0:19090")
	t.Setenv("HTTP_ADDR", "127.0.0.1:18080")
	t.Setenv("HZ_AUTH", "OFF")
	t.Setenv("PUBLIC_BASE_URL", "http://127.0.0.1:18080")
	t.Setenv("HZ_DEV_USER_ID", "42")
	t.Setenv("DRAFT_WORKERS", "4")
	t.Setenv("AUTO_DRAFTS_PER_DAY", "7")
	t.Setenv("HZ_FAKE_AGENT", "1")
	t.Setenv("HZ_REFLECTION", "1")
	t.Setenv("APPLE_TEAM_ID", " abcde12345 ")
	t.Setenv("ANDROID_CERT_SHA256", "ab:cd:"+strings.Repeat("00:", 29)+"ef, "+strings.Repeat("11", 32))
	t.Setenv("TELEGRAM_BOT_USERNAME", "https://t.me/hvatit_bot")
	defer func(f func() bool) { inContainer = f }(inContainer)
	inContainer = func() bool { return false }
	cfg, err := LoadAPI()
	if err != nil {
		t.Fatal(err)
	}
	if cfg.GRPCAddr != "localhost:19090" || cfg.HTTPAddr != "127.0.0.1:18080" || cfg.DevListenAny {
		t.Errorf("addresses: %q %q (without login a wildcard becomes localhost, a loopback host stays)", cfg.GRPCAddr, cfg.HTTPAddr)
	}
	if cfg.AuthEnabled || cfg.AuthMode != AuthOff || cfg.DevUserID != 42 || cfg.OIDCIssuer != "" {
		t.Errorf("dev mode reads no provider: %+v", cfg)
	}
	if cfg.DraftWorkers != 4 || cfg.AutoDraftsPerDay != 7 || !cfg.FakeAgent || !cfg.Reflection {
		t.Errorf("drafts: %+v", cfg)
	}
	if cfg.AppleTeamID != "ABCDE12345" {
		t.Errorf("team id %q", cfg.AppleTeamID)
	}
	want := []string{"AB:CD:" + strings.Repeat("00:", 29) + "EF", strings.TrimSuffix(strings.Repeat("11:", 32), ":")}
	if !slices.Equal(cfg.AndroidCertSHA256, want) {
		t.Errorf("fingerprints %v, want %v", cfg.AndroidCertSHA256, want)
	}
	if cfg.TelegramBotUsername != "hvatit_bot" {
		t.Errorf("bot username %q", cfg.TelegramBotUsername)
	}
}

// Security regression: with HZ_AUTH=off every call is an approved administrator, and the server listened on
// every interface. Without login it stays on this machine unless that is asked for explicitly.
func TestLoadAPIDevModeListensLocally(t *testing.T) {
	apiEnv(t)
	t.Setenv("ANTHROPIC_API_KEY", "sk-ant")
	t.Setenv("HZ_AUTH", "off")
	t.Setenv("HZ_DEV_LISTEN_ANY", "")
	t.Setenv("PUBLIC_BASE_URL", "http://localhost:8080")
	defer func(f func() bool) { inContainer = f }(inContainer)
	inContainer = func() bool { return false }

	for _, tc := range []struct{ grpc, http, wantGRPC, wantHTTP string }{
		{"", "", "localhost:9090", "localhost:8080"}, // the defaults
		{":9090", "[::]:8080", "localhost:9090", "localhost:8080"},
		{"[::1]:9090", "127.0.0.1:8080", "[::1]:9090", "127.0.0.1:8080"},
	} {
		t.Setenv("GRPC_ADDR", tc.grpc)
		t.Setenv("HTTP_ADDR", tc.http)
		cfg, err := LoadAPI()
		if err != nil || cfg.GRPCAddr != tc.wantGRPC || cfg.HTTPAddr != tc.wantHTTP || cfg.DevListenAny {
			t.Errorf("%q %q: %+v %v", tc.grpc, tc.http, cfg, err)
		}
	}
	t.Setenv("GRPC_ADDR", "192.168.1.5:9090")
	t.Setenv("HTTP_ADDR", "")
	if _, err := LoadAPI(); err == nil || !strings.Contains(err.Error(), "HZ_DEV_LISTEN_ANY") {
		t.Errorf("a LAN address without login: %v", err)
	}

	// Asked for (or in a container, whose published ports decide): the address stays, and it is reported.
	t.Setenv("HZ_DEV_LISTEN_ANY", "1")
	if cfg, err := LoadAPI(); err != nil || cfg.GRPCAddr != "192.168.1.5:9090" || !cfg.DevListenAny {
		t.Errorf("HZ_DEV_LISTEN_ANY=1: %+v %v", cfg, err)
	}
	t.Setenv("HZ_DEV_LISTEN_ANY", "")
	inContainer = func() bool { return true }
	t.Setenv("GRPC_ADDR", ":9090")
	if cfg, err := LoadAPI(); err != nil || cfg.GRPCAddr != "[::]:9090" || !cfg.DevListenAny {
		t.Errorf("in a container: %+v %v", cfg, err)
	}

	// With login nothing changes: the cluster listens on [::].
	inContainer = func() bool { return false }
	t.Setenv("HZ_AUTH", "oidc")
	if cfg, err := LoadAPI(); err != nil || cfg.GRPCAddr != "[::]:9090" {
		t.Errorf("with login: %+v %v", cfg, err)
	}
}

// Security regression (minor): a server without login was accepted behind a public site — in a container
// (or behind a proxy on the same host) every visitor of PUBLIC_BASE_URL would have been an administrator.
// HZ_AUTH=off wants a site on this machine, unless HZ_DEV_LISTEN_ANY=1 says the developer knows.
func TestLoadAPIDevModeNeedsALocalSite(t *testing.T) {
	apiEnv(t)
	t.Setenv("ANTHROPIC_API_KEY", "sk-ant")
	t.Setenv("HZ_AUTH", "off")
	defer func(f func() bool) { inContainer = f }(inContainer)
	for _, container := range []bool{false, true} {
		inContainer = func() bool { return container }
		for _, site := range []string{"https://food.example.org", "http://192.168.1.10:8080", "https://localhost.example.org"} {
			t.Setenv("PUBLIC_BASE_URL", site)
			t.Setenv("HZ_DEV_LISTEN_ANY", "")
			if _, err := LoadAPI(); err == nil || !strings.Contains(err.Error(), "PUBLIC_BASE_URL") || !strings.Contains(err.Error(), "HZ_DEV_LISTEN_ANY") {
				t.Errorf("container=%v, site %s without login: %v", container, site, err)
			}
			t.Setenv("HZ_DEV_LISTEN_ANY", "1")
			if cfg, err := LoadAPI(); err != nil || !cfg.DevListenAny {
				t.Errorf("container=%v, site %s with HZ_DEV_LISTEN_ANY=1: %+v %v", container, site, cfg, err)
			}
		}
		t.Setenv("HZ_DEV_LISTEN_ANY", "")
		for _, site := range []string{"http://localhost:8080", "http://127.0.0.1:8080", "http://[::1]:8080", "http://hvatit.localhost"} {
			t.Setenv("PUBLIC_BASE_URL", site)
			if cfg, err := LoadAPI(); err != nil || cfg.DevListenAny != container {
				t.Errorf("container=%v, site %s: %+v %v", container, site, cfg, err)
			}
		}
	}
}

// The operator's declarations and the proxies in front: read as given, refused when they are not what they
// say.
func TestLoadAPIDeclarations(t *testing.T) {
	apiEnv(t)
	t.Setenv("OPENAI_MODEL", "llama")
	t.Setenv("OPENAI_BASE_URL", "http://ollama:11434/v1")
	t.Setenv("WHISPER_BASE_URL", "http://whisper:8000/v1")
	cfg, err := LoadAPI()
	if err != nil {
		t.Fatal(err)
	}
	if cfg.OpenAIProviderName != "" || cfg.OpenAISelfHosted || cfg.WhisperSelfHosted || cfg.TrustedProxies != nil ||
		cfg.AIProviderName() != "OpenAI-совместимая модель (ollama:11434)" || cfg.VoiceSelfHosted() {
		t.Fatalf("nothing declared: %+v", cfg)
	}
	t.Setenv("OPENAI_PROVIDER_NAME", "Ollama")
	t.Setenv("OPENAI_SELF_HOSTED", "true")
	t.Setenv("WHISPER_SELF_HOSTED", "yes")
	t.Setenv("TRUSTED_PROXIES", "127.0.0.1, ::1 172.18.0.0/16,::ffff:10.1.0.0/112,172.18.0.0/16")
	if cfg, err = LoadAPI(); err != nil {
		t.Fatal(err)
	}
	var proxies []string
	for _, p := range cfg.TrustedProxies {
		proxies = append(proxies, p.String())
	}
	if cfg.AIProviderName() != "Ollama (ollama:11434)" || !cfg.AISelfHosted() || !cfg.VoiceSelfHosted() ||
		strings.Join(proxies, " ") != "127.0.0.1/32 ::1/128 172.18.0.0/16 10.1.0.0/16" {
		t.Fatalf("declared: %q %v %v %v", cfg.AIProviderName(), cfg.AISelfHosted(), cfg.VoiceSelfHosted(), proxies)
	}
	t.Setenv("TRUSTED_PROXIES", "None")
	if cfg, err = LoadAPI(); err != nil || cfg.TrustedProxies == nil || len(cfg.TrustedProxies) != 0 {
		t.Fatalf("no proxies: %v %v", cfg.TrustedProxies, err)
	}
	t.Setenv("TRUSTED_PROXIES", "")
	for key, bad := range map[string]string{
		"OPENAI_PROVIDER_NAME": "a\nb", "OPENAI_SELF_HOSTED": "probably", "WHISPER_SELF_HOSTED": "maybe",
		"TRUSTED_PROXIES": "10.0.0.0/33", "LOG_RETENTION": strings.Repeat("д", 101), "BACKUP_RETENTION": "\x07",
	} {
		t.Run(key, func(t *testing.T) {
			t.Setenv(key, bad)
			if _, err := LoadAPI(); err == nil || !strings.Contains(err.Error(), key) {
				t.Errorf("%s=%q: %v", key, bad, err)
			}
		})
	}
	t.Setenv("TRUSTED_PROXIES", "caddy")
	if _, err := LoadAPI(); err == nil || !strings.Contains(err.Error(), "TRUSTED_PROXIES") {
		t.Errorf("a name in TRUSTED_PROXIES: %v", err)
	}
}

// A fake agent needs no model key: `make api` works on a laptop without one.
func TestLoadAPIFakeAgentNeedsNoKey(t *testing.T) {
	apiEnv(t)
	t.Setenv("TELEGRAM_TOKEN", "")
	if _, err := LoadAPI(); err == nil || !strings.Contains(err.Error(), "no AI model") {
		t.Fatalf("a real agent without a model: %v", err)
	}
	t.Setenv("HZ_FAKE_AGENT", "1")
	if _, err := LoadAPI(); err != nil {
		t.Fatalf("fake agent: %v", err)
	}
	// The bot ignores HZ_FAKE_AGENT: it always talks to a model.
	t.Setenv("TELEGRAM_TOKEN", "tg")
	if _, err := Load(); err == nil {
		t.Fatal("the bot started without any model")
	}
}

func TestLoadAPIRejects(t *testing.T) {
	cases := map[string]string{
		"HZ_AUTH":               "keycloak",
		"HZ_DEV_USER_ID":        "0",
		"GRPC_ADDR":             "9090",
		"HTTP_ADDR":             ":0",
		"DRAFT_WORKERS":         "0",
		"AUTO_DRAFTS_PER_DAY":   "many",
		"OIDC_ISSUER":           "id.example.org",
		"OIDC_JWKS_URL":         "/certs",
		"APPLE_TEAM_ID":         "ABC",
		"ANDROID_CERT_SHA256":   "AB:CD",
		"TELEGRAM_BOT_USERNAME": "hvatit bot",
	}
	for key, value := range cases {
		t.Run(key, func(t *testing.T) {
			apiEnv(t)
			t.Setenv("ANTHROPIC_API_KEY", "sk-ant-test")
			t.Setenv(key, value)
			if _, err := LoadAPI(); err == nil || !strings.Contains(err.Error(), key) {
				t.Errorf("%s=%q: %v", key, value, err)
			}
		})
	}

	t.Run("same address", func(t *testing.T) {
		apiEnv(t)
		t.Setenv("ANTHROPIC_API_KEY", "sk-ant-test")
		t.Setenv("GRPC_ADDR", ":8080")
		if _, err := LoadAPI(); err == nil || !strings.Contains(err.Error(), "must differ") {
			t.Errorf("one port for gRPC and HTTP: %v", err)
		}
	})
	t.Run("minio", func(t *testing.T) {
		apiEnv(t)
		t.Setenv("STORAGE_DIR", "")
		t.Setenv("HZ_FAKE_AGENT", "1")
		t.Setenv("MINIO_ENDPOINT", "minio:443")
		t.Setenv("MINIO_ACCESS_KEY", "a")
		if _, err := LoadAPI(); err == nil || !strings.Contains(err.Error(), "S3_SECRET_KEY") || !strings.Contains(err.Error(), "MINIO") {
			t.Errorf("the old names are named in the error too: %v", err)
		}
	})
}
