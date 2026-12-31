// foodbot is the food diary «Хватит жрать»: a Telegram bot that logs the user's meals from photos and
// text, using an LLM agent (Google ADK) on Claude — or on any OpenAI-compatible server (LLM_PROVIDER) —
// with a vision model behind a tool, and the backend of its phone app (docs/app/ADR-0001-app.md, ADR-0002).
//
//	foodbot [bot]   the Telegram bot: long-polls getUpdates, as it always did
//	foodbot api     the app's gRPC API on GRPC_ADDR and its web pages on HTTP_ADDR, plus the draft
//	                workers; sends to Telegram (admin notices, announcements) but never polls it
//	foodbot invite  a one-time invite of a server with HZ_AUTH=local (the first administrator: --admin)
//	foodbot sessions  the device sessions of a server with HZ_AUTH=local; --revoke-all ends a person's
package main

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net"
	"net/http"
	"net/url"
	"os"
	"os/signal"
	"syscall"
	"time"

	adkmodel "google.golang.org/adk/model"

	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/auth"
	"github.com/siriusfreak/hvatit-zhrat/internal/bot"
	"github.com/siriusfreak/hvatit-zhrat/internal/config"
	"github.com/siriusfreak/hvatit-zhrat/internal/diary"
	"github.com/siriusfreak/hvatit-zhrat/internal/httpsite"
	"github.com/siriusfreak/hvatit-zhrat/internal/llm/claude"
	"github.com/siriusfreak/hvatit-zhrat/internal/llm/nebiusvision"
	"github.com/siriusfreak/hvatit-zhrat/internal/llm/visionclient"
	"github.com/siriusfreak/hvatit-zhrat/internal/nutrition/openfoodfacts"
	"github.com/siriusfreak/hvatit-zhrat/internal/rpc"
	"github.com/siriusfreak/hvatit-zhrat/internal/speech/whisper"
	"github.com/siriusfreak/hvatit-zhrat/internal/storage/objects"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
	"github.com/siriusfreak/hvatit-zhrat/internal/web/tavily"
)

// version is set at build time: -ldflags "-X main.version=<tag>" (Dockerfile, Makefile).
var version = "dev"

const usage = `usage: foodbot [bot|api|invite|sessions|open-signup]

  bot       the Telegram bot (default)
  api       the app's gRPC API (GRPC_ADDR, default :9090) and web pages (HTTP_ADDR, default :8080)
  invite    a one-time invite for a server with HZ_AUTH=local; prints the code and its link
              foodbot invite [--admin] [--name NAME] [--ttl 168h] [--for-user ID]
            needs DATABASE_URL and PUBLIC_BASE_URL; the first administrator: foodbot invite --admin
  sessions  the device sessions of a server with HZ_AUTH=local: the live ones, or one person's
              foodbot sessions [--user ID [--revoke-all]]
            needs DATABASE_URL; --revoke-all signs that person out on every device
  open-signup  lets the next N new people of a server with HZ_AUTH=oidc in without approval
              foodbot open-signup [--slots N [--ttl 720h] | --close]
            needs DATABASE_URL; without flags: how many places are taken

Configuration is in environment variables: configs/.env.example, docs/app/ADR-0001-app.md, ADR-0002.
`

// Shutdown budget of `foodbot api`; the pod's terminationGracePeriodSeconds is 60.
const (
	grpcStopTimeout   = 10 * time.Second
	httpStopTimeout   = 5 * time.Second
	draftsStopTimeout = 40 * time.Second
	// backgroundStopTimeout: photo removals of deleted accounts, cancelled last, only log what they leave.
	backgroundStopTimeout = 3 * time.Second
)

func main() {
	mode, rest, err := parseMode(os.Args[1:])
	if err != nil {
		fmt.Fprintf(os.Stderr, "foodbot: %v\n\n%s", err, usage)
		os.Exit(2)
	}
	switch mode {
	case "help":
		fmt.Print(usage)
	case "api":
		os.Exit(runAPI())
	case "invite":
		os.Exit(runInvite(rest, os.Stdout, os.Stderr))
	case "sessions":
		os.Exit(runSessions(rest, os.Stdout, os.Stderr))
	case "open-signup":
		os.Exit(runOpenSignup(rest, os.Stdout, os.Stderr))
	default:
		os.Exit(runBot())
	}
}

// parseMode reads the subcommand: none or "bot" is the bot, "api" the app's backend, "invite" an invite and
// "sessions" the device sessions (whose flags are rest).
func parseMode(args []string) (mode string, rest []string, err error) {
	if len(args) == 0 {
		return "bot", nil, nil
	}
	switch args[0] {
	case "bot", "api":
		if len(args) > 1 {
			return "", nil, fmt.Errorf("unexpected arguments after %q: %q", args[0], args[1:])
		}
		return args[0], nil, nil
	case "invite", "sessions", "open-signup":
		return args[0], args[1:], nil
	case "help", "-h", "-help", "--help":
		return "help", nil, nil
	}
	return "", nil, fmt.Errorf("unknown command %q", args[0])
}

func newLogger(level slog.Level) *slog.Logger {
	logger := slog.New(slog.NewJSONHandler(os.Stdout, &slog.HandlerOptions{Level: level}))
	slog.SetDefault(logger)
	return logger
}

// warnDeprecated says once, at the start, which old variable names the configuration still uses.
func warnDeprecated(logger *slog.Logger, names string) {
	if names != "" {
		logger.Warn("configuration uses old variable names: they are read for now, rename them (configs/.env.example)",
			"names", names)
	}
}

// newObjects builds the photo storage (STORAGE_BACKEND: an S3 bucket or a directory) and probes it. A config
// error is returned as err; an unreachable backend is not an error (storageErr): both processes start
// degraded and recover by Watch.
func newObjects(ctx context.Context, cfg *config.Config) (objs *objects.Client, storageErr, err error) {
	switch cfg.StorageBackend {
	case config.StorageFS:
		objs, err = objects.NewFS(cfg.StorageDir)
	default:
		objs, err = objects.New(objects.Config{
			Endpoint:    cfg.S3Endpoint,
			AccessKey:   cfg.S3AccessKey,
			SecretKey:   cfg.S3SecretKey,
			Bucket:      cfg.S3Bucket,
			Region:      cfg.S3Region,
			UseSSL:      cfg.S3UseSSL,
			InsecureTLS: cfg.S3InsecureTLS,
		})
	}
	if err != nil {
		return nil, nil, err
	}
	return objs, objs.EnsureBucket(ctx), nil
}

// offUserAgent is what Open Food Facts is told about this server: OFF_USER_AGENT, or the program, its
// version and the site (their way to reach the operator).
func offUserAgent(cfg *config.Config) string {
	if cfg.OFFUserAgent != "" {
		return cfg.OFFUserAgent
	}
	if cfg.PublicBaseURL != "" {
		return fmt.Sprintf("hvatit-zhrat/%s (+%s)", version, cfg.PublicBaseURL)
	}
	return "hvatit-zhrat/" + version
}

// newNutritionist builds the agent exactly as the bot always did.
func newNutritionist(cfg *config.Config, m models, store *postgres.Store, logger *slog.Logger) (*agent.Nutritionist, *tavily.Client, *agent.SessionRegistry) {
	off := openfoodfacts.New(offUserAgent(cfg))
	var tav *tavily.Client
	if cfg.TavilyAPIKey != "" {
		tav = tavily.New(cfg.TavilyAPIKey)
	}
	sessions := agent.NewSessionRegistry()
	nutritionist := agent.New(m.reasoning, m.vision, tav, store, off, sessions, cfg.MaxToolCalls, logger)
	if m.fast != nil {
		nutritionist.SetFastModel(m.fast)
	}
	return nutritionist, tav, sessions
}

// newWhisper is the speech-to-text client; nil (voice off) unless an endpoint is configured.
func newWhisper(cfg *config.Config, logger *slog.Logger) *whisper.Client {
	return whisper.New(whisper.Config{
		BaseURL:  cfg.WhisperBaseURL,
		Model:    cfg.WhisperModel,
		Language: cfg.WhisperLanguage,
		APIKey:   cfg.WhisperAPIKey,
	}, logger)
}

// runBot is the Telegram bot.
func runBot() int {
	cfg, err := config.Load()
	if err != nil {
		// Logger not built yet — use the default.
		slog.Default().Error("load config", "err", err)
		return 1
	}
	logger := newLogger(cfg.LogLevel)
	warnDeprecated(logger, cfg.DeprecatedNames())

	ctx, cancel := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer cancel()

	store, err := postgres.NewStore(ctx, cfg.DatabaseURL)
	if err != nil {
		logger.Error("postgres init", "err", err)
		return 1
	}
	defer store.Close()

	// The photo storage is OPTIONAL at runtime: it only backs "edit by reply" re-analysis of old photos. A
	// dead backend must not take the whole bot down (it once did: 137 restarts in 12 h over a 503). Config
	// errors are still fatal; a failure to reach it puts us in a loud DEGRADED mode instead.
	objs, storageErr, err := newObjects(ctx, cfg)
	if err != nil {
		logger.Error("photo storage config", "err", err)
		return 1
	}
	if storageErr != nil {
		logger.Error("PHOTO STORAGE UNAVAILABLE — starting in DEGRADED mode: photos will NOT be persisted, edit-by-photo is disabled until it recovers",
			"storage", objs.Describe(), "err", storageErr)
	}

	models := newModels(cfg, logger)
	nutritionist, tav, sessions := newNutritionist(cfg, models, store, logger)

	// Voice messages: optional, and off unless an endpoint is configured.
	stt := newWhisper(cfg, logger)

	tg := telegram.NewClient(cfg.TelegramToken)
	svc := bot.New(tg, cfg.TelegramAdminUsers, store, objs, nutritionist, sessions, stt, logger)
	svc.SetPublicBaseURL(cfg.PublicBaseURL)
	if cfg.PublicBaseURL == "" {
		logger.Warn("PUBLIC_BASE_URL is not set: /app (the import key for the phone app) answers that the app is not set up here")
	}

	// Loud storage alerts: admins hear about a degraded start, every outage
	// and every recovery in Telegram, not just in the logs.
	if storageErr != nil {
		svc.NotifyAdmins(ctx, fmt.Sprintf(
			"🚨 <b>Хранилище фото недоступно</b> — бот запущен в <b>деградированном режиме</b>.\n"+
				"Фото НЕ сохраняются, правка по старым фото не работает; текст и распознавание — работают.\n"+
				"хранилище: <code>%s</code>\nошибка: <code>%s</code>\n"+
				"Проверяю каждые 30 с, напишу, когда поднимется.",
			telegram.EscapeHTML(objs.Describe()), telegram.EscapeHTML(storageErr.Error())))
	}
	objs.OnChange(func(up bool, err error) {
		if up {
			logger.Info("photo storage recovered — back to normal")
			svc.NotifyAdmins(ctx, "✅ <b>Хранилище фото снова доступно</b> — фото сохраняются, правка по фото работает.")
			return
		}
		logger.Error("PHOTO STORAGE WENT DOWN — degraded mode: photos not persisted, edit-by-photo disabled", "err", err)
		svc.NotifyAdmins(ctx, fmt.Sprintf(
			"🚨 <b>Хранилище фото упало</b> — деградированный режим (фото не сохраняются).\nошибка: <code>%s</code>\nПроверяю каждые 30 с.",
			telegram.EscapeHTML(err.Error())))
	})
	go objs.Watch(ctx, 30*time.Second, 2*time.Minute)

	logger.Info("foodbot ready",
		"version", version,
		"llm_provider", models.provider,
		"reasoning_model", models.reasoning.Name(),
		"vision_model", models.visionModel,
		"storage", objs.Describe(),
		"storage_available", objs.Available(),
		"tavily_enabled", tav != nil,
		"voice_enabled", stt != nil,
		"whisper_model", cfg.WhisperModel,
		"reasoning_effort", models.effort,
		"fast_model", models.fastModel(),
		"admins", len(cfg.TelegramAdminUsers),
		"public_base_url", cfg.PublicBaseURL)

	if err := svc.Run(ctx); err != nil && ctx.Err() == nil {
		logger.Error("bot exited", "err", err)
		return 1
	}
	logger.Info("foodbot stopped")
	return 0
}

// runAPI is the app's backend: gRPC, the web pages and the draft workers in one process.
func runAPI() int {
	cfg, err := config.LoadAPI()
	if err != nil {
		slog.Default().Error("load config", "err", err)
		return 1
	}
	logger := newLogger(cfg.LogLevel)
	warnDeprecated(logger, cfg.DeprecatedNames())

	ctx, cancel := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer cancel()

	store, err := postgres.NewStore(ctx, cfg.DatabaseURL)
	if err != nil {
		logger.Error("postgres init", "err", err)
		return 1
	}
	defer store.Close()

	// The AI consents are for the provider the consent screen named: those of another one are withdrawn
	// before any draft worker runs, so the app asks again and names this one (ADR-0002 O5).
	aiProvider := cfg.AIProviderName()
	attributed, withdrawn, err := store.ReconcileAIConsent(ctx, aiProvider)
	if err != nil {
		logger.Error("AI consents", "err", err)
		return 1
	}
	switch {
	case withdrawn > 0:
		logger.Warn("the AI provider changed: consents given for the previous one are withdrawn, the app asks again",
			"ai_provider", aiProvider, "withdrawn", withdrawn)
	case attributed > 0:
		logger.Info("AI consents from before providers were recorded are taken as given for this one",
			"ai_provider", aiProvider, "consents", attributed)
	}

	// Photo storage is mandatory for uploads, but an outage must not stop the API: photo calls answer
	// UNAVAILABLE + STORAGE_UNAVAILABLE (the phone keeps its queue) until Watch sees it back.
	objs, storageErr, err := newObjects(ctx, cfg)
	if err != nil {
		logger.Error("photo storage config", "err", err)
		return 1
	}
	if storageErr != nil {
		logger.Error("PHOTO STORAGE UNAVAILABLE — the API starts anyway: photo calls answer UNAVAILABLE until it recovers",
			"storage", objs.Describe(), "err", storageErr)
	}
	objs.OnChange(func(up bool, err error) {
		if up {
			logger.Info("photo storage recovered — photo uploads work again")
			return
		}
		logger.Error("PHOTO STORAGE WENT DOWN — photo calls answer UNAVAILABLE until it recovers", "err", err)
	})
	go objs.Watch(ctx, 30*time.Second, 2*time.Minute)

	models := newModels(cfg, logger)
	nutritionist, tav, _ := newNutritionist(cfg, models, store, logger)
	stt := newWhisper(cfg, logger)

	drafts := diary.New(store, objs, nutritionist, stt, diary.Options{
		Workers:          cfg.DraftWorkers,
		TurnTimeout:      10 * time.Minute,
		MaxPhotos:        10,
		AutoDraftsPerDay: cfg.AutoDraftsPerDay,
		FakeAgent:        cfg.FakeAgent,
		DatabaseURL:      cfg.DatabaseURL,
		AIProvider:       aiProvider,
	}, logger)

	// Telegram is optional here and only ever SENDS (admin notices of new accounts, announcements):
	// getUpdates has one consumer per token, the bot.
	var hooks rpc.TelegramHooks
	if cfg.TelegramToken != "" {
		hooks = bot.NewAppHooks(telegram.NewClient(cfg.TelegramToken), cfg.TelegramAdminUsers, store, logger)
	}

	var checker *auth.Checker
	switch cfg.AuthMode {
	case config.AuthOIDC:
		checker = auth.NewChecker(auth.Options{
			Issuer:     cfg.OIDCIssuer,
			ClientID:   cfg.OIDCClientID,
			Audience:   cfg.OIDCAudience,
			JWKSURL:    cfg.OIDCJWKSURL,
			RolesClaim: cfg.OIDCRolesClaim,
			RequireAZP: cfg.OIDCRequireAZP,
			Scopes:     cfg.OIDCScopes,
		})
	case config.AuthLocal:
		logger.Info("HZ_AUTH=local — sign-in by one-time invites; the first administrator: foodbot invite --admin")
	case config.AuthOff:
		logger.Warn("HZ_AUTH=off — NO LOGIN: every call is the dev user, an administrator. Never outside a laptop.",
			"dev_user", cfg.DevUserID)
		if cfg.DevListenAny {
			logger.Warn("HZ_AUTH=off and listening beyond localhost (HZ_DEV_LISTEN_ANY or a container): whoever reaches "+
				"these ports is an administrator — publish them on 127.0.0.1 only (docker compose: \"127.0.0.1:9090:9090\")",
				"grpc_addr", cfg.GRPCAddr, "http_addr", cfg.HTTPAddr)
		}
	}

	var foods rpc.FoodSearcher
	if !cfg.FakeAgent { // the end-to-end runs stay offline and deterministic
		foods = openfoodfacts.New(offUserAgent(cfg))
	}
	deps := &rpc.Deps{
		Foods:          foods,
		Store:          store,
		Objects:        objs,
		Agent:          nutritionist,
		STT:            stt,
		Drafts:         drafts,
		Log:            logger,
		Version:        version,
		PublicBaseURL:  cfg.PublicBaseURL,
		TelegramBot:    cfg.TelegramBotUsername,
		AdminTGIDs:     cfg.TelegramAdminUsers,
		TrustedProxies: cfg.TrustedProxies,
		Auth: rpc.AuthSettings{
			Mode:     rpc.AuthMode(cfg.AuthMode),
			Enabled:  cfg.AuthEnabled,
			Issuer:   cfg.OIDCIssuer,
			ClientID: cfg.OIDCClientID,
			Scopes:   cfg.OIDCScopes,
		},
		Site: rpc.SiteInfo{
			InstanceName: cfg.InstanceName,
			OperatorName: cfg.SiteOperatorName,
			Contact:      cfg.SupportContact,
		},
		Telegram: hooks,
		System: rpc.SystemInfo{
			LLMProvider:    models.provider,
			ReasoningModel: models.reasoning.Name(),
			VisionModel:    models.visionModel,
			VoiceEnabled:   stt != nil,
			WebSearch:      tav != nil,
			AIProvider:     aiProvider,
		},
		Now: time.Now,
	}

	stopping, beginStop := context.WithCancel(context.Background())
	defer beginStop()
	background := accounts.NewLifetime()
	defer background.End(0)
	grpcServer, health, err := rpc.NewGRPCServer(deps, checker, rpc.ServerOptions{
		ApproveRole: cfg.OIDCApproveRole,
		AdminRole:   cfg.OIDCAdminRole,
		DevUserID:   cfg.DevUserID,
		Reflection:  cfg.Reflection,
		Shutdown:    stopping,
		Background:  background,
	})
	if err != nil {
		logger.Error("grpc server", "err", err)
		return 1
	}
	site, err := httpsite.New(siteConfig(cfg, stt != nil, tav != nil, logger))
	if err != nil {
		logger.Error("web pages", "err", err)
		return 1
	}
	httpServer := &http.Server{
		Handler:           site,
		ReadHeaderTimeout: 10 * time.Second,
		ReadTimeout:       30 * time.Second,
		WriteTimeout:      30 * time.Second,
		IdleTimeout:       2 * time.Minute,
		ErrorLog:          slog.NewLogLogger(logger.Handler(), slog.LevelWarn),
	}

	grpcLis, err := listen(cfg.GRPCAddr, logger)
	if err != nil {
		logger.Error("listen grpc", "addr", cfg.GRPCAddr, "err", err)
		return 1
	}
	httpLis, err := listen(cfg.HTTPAddr, logger)
	if err != nil {
		_ = grpcLis.Close()
		logger.Error("listen http", "addr", cfg.HTTPAddr, "err", err)
		return 1
	}

	serveErr := make(chan error, 2)
	go func() {
		if err := grpcServer.Serve(grpcLis); err != nil {
			serveErr <- fmt.Errorf("grpc: %w", err)
		}
	}()
	go func() {
		if err := httpServer.Serve(httpLis); err != nil && !errors.Is(err, http.ErrServerClosed) {
			serveErr <- fmt.Errorf("http: %w", err)
		}
	}()
	draftsCtx, stopDrafts := context.WithCancel(context.Background())
	defer stopDrafts()
	draftsDone := make(chan error, 1)
	go func() { draftsDone <- drafts.Run(draftsCtx) }()
	// Reports marked done go after FEEDBACK_RETENTION_DAYS (ADR-0006 §1.1), checked once a day.
	go rpc.RunFeedbackRetention(ctx, deps, cfg.FeedbackRetentionDays, 24*time.Hour)

	logger.Info("foodbot api ready",
		"version", version,
		"grpc_addr", grpcLis.Addr().String(),
		"http_addr", httpLis.Addr().String(),
		"instance", cfg.InstanceName,
		"auth_mode", string(cfg.AuthMode),
		"oidc_issuer", cfg.OIDCIssuer,
		"oidc_client", cfg.OIDCClientID,
		"draft_workers", cfg.DraftWorkers,
		"auto_drafts_per_day", cfg.AutoDraftsPerDay,
		"fake_agent", cfg.FakeAgent,
		"reflection", cfg.Reflection,
		"telegram_send", hooks != nil,
		"llm_provider", models.provider,
		"ai_provider", aiProvider,
		"reasoning_model", models.reasoning.Name(),
		"vision_model", models.visionModel,
		"voice_enabled", stt != nil,
		"tavily_enabled", tav != nil,
		"storage", objs.Describe(),
		"storage_available", objs.Available(),
		"public_base_url", cfg.PublicBaseURL,
		"pages_dir", cfg.PagesDir,
		"admins", len(cfg.TelegramAdminUsers),
		"feedback_retention_days", cfg.FeedbackRetentionDays)

	exit, draftsReturned := 0, false
	select {
	case <-ctx.Done():
		logger.Info("foodbot api stopping")
	case err := <-serveErr:
		logger.Error("server failed", "err", err)
		exit = 1
	case err := <-draftsDone:
		// Run returns only when its context ends: anything else means no drafts get processed.
		logger.Error("draft workers stopped", "err", err)
		exit, draftsReturned = 1, true
	}

	// No new calls first (health NOT_SERVING, then the listeners close), streams end at once (the app
	// reconnects), calls in flight get grpcStopTimeout; then the pages and the draft workers.
	health.Shutdown()
	beginStop()
	rpc.StopGracefully(grpcServer, health, grpcStopTimeout)
	httpCtx, cancelHTTP := context.WithTimeout(context.Background(), httpStopTimeout)
	if err := httpServer.Shutdown(httpCtx); err != nil {
		logger.Warn("http shutdown", "err", err)
	}
	cancelHTTP()
	stopDrafts()
	if !draftsReturned {
		select {
		case err := <-draftsDone:
			if err != nil && !errors.Is(err, context.Canceled) {
				logger.Warn("draft workers ended with an error", "err", err)
			}
		case <-time.After(draftsStopTimeout):
			logger.Warn("draft workers did not stop in time; their drafts return to the queue later", "waited", draftsStopTimeout)
		}
	}
	// Last, the photo removals of deleted accounts: they had the whole shutdown, now they log what is left.
	if !background.End(backgroundStopTimeout) {
		logger.Warn("photo removals of deleted accounts did not stop in time", "waited", backgroundStopTimeout)
	}
	logger.Info("foodbot api stopped")
	return exit
}

// siteConfig is what the pages say about this server (ADR-0002, O4–O5).
func siteConfig(cfg *config.Config, voice, webSearch bool, logger *slog.Logger) httpsite.Config {
	loginHost := ""
	if u, err := url.Parse(cfg.OIDCIssuer); err == nil {
		loginHost = u.Host
	}
	return httpsite.Config{
		PublicBaseURL:         cfg.PublicBaseURL,
		AppleTeamID:           cfg.AppleTeamID,
		AndroidCertSHA256:     cfg.AndroidCertSHA256,
		TelegramBot:           cfg.TelegramBotUsername,
		InstanceName:          cfg.InstanceName,
		OperatorName:          cfg.SiteOperatorName,
		Contact:               cfg.SupportContact,
		DataLocation:          cfg.DataLocation,
		AIKind:                cfg.AIKind(),
		AIName:                cfg.AIProviderName(),
		AIHost:                cfg.AIHosts(),
		AISelfHosted:          cfg.AISelfHosted(),
		AuthMode:              string(cfg.AuthMode),
		LoginHost:             loginHost,
		Voice:                 voice,
		VoiceHost:             cfg.VoiceHost(),
		VoiceSelfHosted:       cfg.VoiceSelfHosted(),
		WebSearch:             webSearch,
		LogRetention:          cfg.LogRetention,
		BackupRetention:       cfg.BackupRetention,
		FeedbackRetentionDays: cfg.FeedbackRetentionDays,
		FeedbackTelegram:      cfg.TelegramToken != "" && hasPositive(cfg.TelegramAdminUsers),
		IOSAppURL:             cfg.IOSAppURL,
		AndroidAppURL:         cfg.AndroidAppURL,
		AndroidTestersURL:     cfg.AndroidTestersURL,
		PagesDir:              cfg.PagesDir,
		Log:                   logger,
	}
}

// hasPositive: one of the ids is a real Telegram user (the notices skip the rest).
func hasPositive(ids []int64) bool {
	for _, id := range ids {
		if id > 0 {
			return true
		}
	}
	return false
}

// listen opens a TCP listener. "[::]:port" is a dual-stack socket (IPv6 and IPv4); on a host without any
// IPv6 (a container started with it disabled) it falls back to the IPv4 wildcard instead of failing.
func listen(addr string, logger *slog.Logger) (net.Listener, error) {
	lis, err := net.Listen("tcp", addr)
	if err == nil || !errors.Is(err, syscall.EAFNOSUPPORT) {
		return lis, err
	}
	host, port, splitErr := net.SplitHostPort(addr)
	if splitErr != nil || host != "::" {
		return nil, err
	}
	logger.Warn("no IPv6 on this host: listening on IPv4 only", "addr", addr)
	return net.Listen("tcp4", net.JoinHostPort("0.0.0.0", port))
}

// models are the three LLM roles of the bot, all from one provider.
type models struct {
	provider  string // "claude" or "openai", for the startup log and GetSystemStatus
	reasoning adkmodel.LLM
	// fast does bulk structured work; nil means the reasoning model does it.
	fast        adkmodel.LLM
	vision      agent.Vision
	visionModel string
	effort      string
}

func (m models) fastModel() string {
	if m.fast == nil {
		return ""
	}
	return m.fast.Name()
}

// newModels builds the provider's models: Claude with LLM_PROVIDER=anthropic (the default when
// ANTHROPIC_API_KEY is set), otherwise the OpenAI-compatible server of OPENAI_* (rolling back from Claude
// means dropping the key).
func newModels(cfg *config.Config, logger *slog.Logger) models {
	if cfg.UseClaude() {
		return models{
			provider:    "claude",
			reasoning:   claude.New(cfg.AnthropicAPIKey, cfg.ClaudeModel, cfg.ClaudeEffort, logger),
			fast:        claude.New(cfg.AnthropicAPIKey, cfg.ClaudeFastModel, cfg.ClaudeEffort, logger),
			vision:      claude.NewVision(cfg.AnthropicAPIKey, cfg.ClaudeVisionModel, cfg.ClaudeEffort, logger),
			visionModel: cfg.ClaudeVisionModel,
			effort:      cfg.ClaudeEffort,
		}
	}
	llm := nebiusvision.New(cfg.OpenAIAPIKey, cfg.OpenAIModel, cfg.OpenAIBaseURL, logger)
	llm.SetReasoningEffort(cfg.OpenAIReasoningEffort)
	m := models{
		provider:    "openai",
		reasoning:   llm,
		vision:      visionclient.New(cfg.OpenAIAPIKey, cfg.OpenAIVisionModel, cfg.OpenAIVisionBaseURL, logger),
		visionModel: cfg.OpenAIVisionModel,
		effort:      cfg.OpenAIReasoningEffort,
	}
	if cfg.OpenAIFastModel != "" {
		fast := nebiusvision.New(cfg.OpenAIAPIKey, cfg.OpenAIFastModel, cfg.OpenAIBaseURL, logger)
		fast.SetReasoningEffort(cfg.OpenAIReasoningEffort)
		m.fast = fast
	}
	return m
}

// cliLogger is the log of a one-shot command: warnings and errors only, to stderr.
func cliLogger(w io.Writer) *slog.Logger {
	return slog.New(slog.NewTextHandler(w, &slog.HandlerOptions{Level: slog.LevelWarn}))
}
