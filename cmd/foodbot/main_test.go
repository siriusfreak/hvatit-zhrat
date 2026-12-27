package main

import (
	"bytes"
	"context"
	"errors"
	"io"
	"log/slog"
	"os"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/config"
	"github.com/siriusfreak/hvatit-zhrat/internal/llm/claude"
	"github.com/siriusfreak/hvatit-zhrat/internal/llm/nebiusvision"
	"github.com/siriusfreak/hvatit-zhrat/internal/llm/visionclient"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

func TestNewModelsClaude(t *testing.T) {
	m := newModels(&config.Config{
		LLMProvider:       config.LLMAnthropic,
		AnthropicAPIKey:   "key",
		ClaudeModel:       "claude-sonnet-5-5",
		ClaudeFastModel:   "claude-haiku-5-5",
		ClaudeVisionModel: "claude-sonnet-5-5",
		ClaudeEffort:      "low",
		OpenAIAPIKey:      "ignored",
		OpenAIModel:       "deepseek-ai/DeepSeek-V4-Pro-0813",
		OpenAIFastModel:   "deepseek-ai/DeepSeek-V4-Flash-0731",
	}, slog.New(slog.NewTextHandler(io.Discard, nil)))
	if _, ok := m.reasoning.(*claude.Model); !ok || m.reasoning.Name() != "claude-sonnet-5-5" {
		t.Fatalf("reasoning %T %s", m.reasoning, m.reasoning.Name())
	}
	if _, ok := m.fast.(*claude.Model); !ok || m.fastModel() != "claude-haiku-5-5" {
		t.Fatalf("fast %T %s", m.fast, m.fastModel())
	}
	if v, ok := m.vision.(*claude.Vision); !ok || v.Model() != "claude-sonnet-5-5" {
		t.Fatalf("vision %T", m.vision)
	}
	if m.provider != "claude" || m.effort != "low" {
		t.Fatalf("models %+v", m)
	}
}

func TestNewModelsOpenAICompatible(t *testing.T) {
	cfg := &config.Config{
		LLMProvider:           config.LLMOpenAI,
		OpenAIAPIKey:          "key",
		OpenAIBaseURL:         "https://llm.example.org/v1",
		OpenAIModel:           "deepseek-ai/DeepSeek-V4-Pro-0813",
		OpenAIVisionBaseURL:   "https://llm.example.org/v1",
		OpenAIVisionModel:     "moonshotai/Kimi-K3",
		OpenAIReasoningEffort: "low",
		ClaudeModel:           "claude-sonnet-5-5", // defaults are always filled in; not the provider, no Claude
	}
	m := newModels(cfg, slog.New(slog.NewTextHandler(io.Discard, nil)))
	if _, ok := m.reasoning.(*nebiusvision.Model); !ok || m.reasoning.Name() != "deepseek-ai/DeepSeek-V4-Pro-0813" {
		t.Fatalf("reasoning %T", m.reasoning)
	}
	if v, ok := m.vision.(*visionclient.Client); !ok || v.Model() != "moonshotai/Kimi-K3" {
		t.Fatalf("vision %T", m.vision)
	}
	if m.fast != nil || m.provider != "openai" {
		t.Fatalf("no OPENAI_FAST_MODEL, no fast model: %+v", m)
	}

	cfg.OpenAIFastModel = "deepseek-ai/DeepSeek-V4-Flash-0731"
	if m := newModels(cfg, nil); m.fastModel() != "deepseek-ai/DeepSeek-V4-Flash-0731" {
		t.Fatalf("fast %T %s", m.fast, m.fastModel())
	}
}

func TestParseMode(t *testing.T) {
	cases := []struct {
		args []string
		want string
		rest []string
		ok   bool
	}{
		{nil, "bot", nil, true}, // the bot stays the default: the old Deployment has no args
		{[]string{"bot"}, "bot", nil, true},
		{[]string{"api"}, "api", nil, true},
		{[]string{"invite"}, "invite", []string{}, true},
		{[]string{"invite", "--admin", "--name", "Иван"}, "invite", []string{"--admin", "--name", "Иван"}, true},
		{[]string{"sessions", "--user", "-5"}, "sessions", []string{"--user", "-5"}, true},
		{[]string{"--help"}, "help", nil, true},
		{[]string{"-h"}, "help", nil, true},
		{[]string{"serve"}, "", nil, false},
		{[]string{"api", "extra"}, "", nil, false},
	}
	for _, c := range cases {
		got, rest, err := parseMode(c.args)
		if got != c.want || (err == nil) != c.ok || !slices.Equal(rest, c.rest) {
			t.Errorf("parseMode(%q) = %q %q, %v; want %q %q (ok=%v)", c.args, got, rest, err, c.want, c.rest, c.ok)
		}
	}
}

func TestOFFUserAgent(t *testing.T) {
	if got := offUserAgent(&config.Config{PublicBaseURL: "https://food.example.org"}); got != "hvatit-zhrat/"+version+" (+https://food.example.org)" {
		t.Errorf("with a site: %q", got)
	}
	if got := offUserAgent(&config.Config{}); got != "hvatit-zhrat/"+version {
		t.Errorf("without one: %q", got)
	}
	if got := offUserAgent(&config.Config{OFFUserAgent: "food/1 (a@b.c)", PublicBaseURL: "https://x"}); got != "food/1 (a@b.c)" {
		t.Errorf("OFF_USER_AGENT: %q", got)
	}
}

// What the pages are told about a server comes from its configuration: the owner's Claude with its bot and
// in-cluster voice (declared its own), a self-hosted one on an OpenAI-compatible service with invites.
func TestSiteConfig(t *testing.T) {
	c := siteConfig(&config.Config{
		PublicBaseURL: "https://food.example.org", LLMProvider: config.LLMAnthropic, AuthMode: config.AuthOIDC,
		OIDCIssuer: "https://id.example.org/realms/main", TelegramBotUsername: "food_bot", InstanceName: "Хватит жрать",
		SiteOperatorName: "Оператор", SupportContact: "a@example.org", DataLocation: "Германия",
		WhisperBaseURL: "http://whisper.whisper.svc.cluster.local:8000/v1", WhisperSelfHosted: true,
		LogRetention: "30 дней", BackupRetention: "до 6 месяцев",
	}, true, true, nil)
	if c.AIKind != "anthropic" || c.AIName != "Anthropic (Claude)" || c.AIHost != "" || c.AISelfHosted || c.AuthMode != "oidc" ||
		c.LoginHost != "id.example.org" || !c.Voice || c.VoiceHost != "whisper.whisper.svc.cluster.local:8000" || !c.VoiceSelfHosted ||
		!c.WebSearch || c.TelegramBot != "food_bot" || c.OperatorName != "Оператор" || c.DataLocation != "Германия" ||
		c.LogRetention != "30 дней" || c.BackupRetention != "до 6 месяцев" {
		t.Fatalf("owner-like: %+v", c)
	}
	c = siteConfig(&config.Config{
		PublicBaseURL: "https://food.example.net", LLMProvider: config.LLMOpenAI, OpenAIBaseURL: "https://openrouter.ai/api/v1",
		OpenAIVisionBaseURL: "https://openrouter.ai/api/v1", AuthMode: config.AuthLocal, WhisperBaseURL: "https://api.openai.com/v1",
	}, true, false, nil)
	if c.AIKind != "openai" || c.AIName != "OpenAI-совместимая модель (openrouter.ai)" || c.AIHost != "openrouter.ai" || c.AISelfHosted ||
		c.AuthMode != "local" || c.LoginHost != "" || c.VoiceHost != "api.openai.com" || c.VoiceSelfHosted || c.WebSearch {
		t.Fatalf("self-hosted: %+v", c)
	}
}

// inviteEnv is what `foodbot invite` reads, against the test database; it returns the database URL.
func inviteEnv(t *testing.T) string {
	t.Helper()
	dsn := os.Getenv("FOODBOT_TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("FOODBOT_TEST_DATABASE_URL is not set")
	}
	t.Setenv("DATABASE_URL", dsn)
	t.Setenv("PUBLIC_BASE_URL", "https://food.example.org/")
	t.Setenv("HZ_AUTH", "local")
	return dsn
}

var inviteCodeRE = regexp.MustCompile(`Код:\s+([0-9A-Z]{4}-[0-9A-Z]{4}-[0-9A-Z]{4})\n\s+Ссылка:\s+(\S+)`)

// The first administrator: `foodbot invite --admin` prints a code and its link, and the code makes an
// administrator in the app.
func TestRunInvite(t *testing.T) {
	store, err := postgres.NewStore(context.Background(), inviteEnv(t))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = store.Close() })
	var out, errb bytes.Buffer
	if code := runInvite([]string{"--admin", "--name", "Иван", "--ttl", "48h"}, &out, &errb); code != 0 {
		t.Fatalf("exit %d: %s", code, errb.String())
	}
	m := inviteCodeRE.FindStringSubmatch(out.String())
	if m == nil {
		t.Fatalf("no code and link in:\n%s", out.String())
	}
	code, link := m[1], m[2]
	if link != "https://food.example.org/join#code="+code || !strings.Contains(out.String(), "администратор «Иван»") ||
		!strings.Contains(out.String(), "только его хэш") || errb.Len() != 0 {
		t.Fatalf("output:\n%s\nstderr: %s", out.String(), errb.String())
	}

	svc := accounts.New(store, nil, accounts.Policy{}, slog.New(slog.NewTextHandler(io.Discard, nil)))
	res, err := svc.RedeemInvite(context.Background(), accounts.RedeemRequest{Code: code, Platform: "ios"})
	if err != nil {
		t.Fatalf("the printed code: %v", err)
	}
	t.Cleanup(func() { _, _ = store.DeleteUserData(context.Background(), res.Account.UserID) })
	if !res.Created || !res.Account.IsAdmin || res.Account.DisplayName != "Иван" {
		t.Fatalf("redeemed: %+v", res)
	}
	invs, err := svc.ListInvites(context.Background(), true)
	if err != nil {
		t.Fatal(err)
	}
	for _, inv := range invs {
		if inv.UsedByUserID == res.Account.UserID {
			if d := inv.ExpiresAt.Sub(inv.CreatedAt); d != 48*time.Hour {
				t.Fatalf("--ttl 48h: %v", d)
			}
		}
	}

	// A second device of that administrator, and an invite for nobody.
	out.Reset()
	if code := runInvite([]string{"--for-user", strconv.FormatInt(res.Account.UserID, 10)}, &out, &errb); code != 0 ||
		!strings.Contains(out.String(), "новое устройство пользователя") {
		t.Fatalf("--for-user: %d %s %s", code, out.String(), errb.String())
	}
	m = inviteCodeRE.FindStringSubmatch(out.String())
	again, err := svc.RedeemInvite(context.Background(), accounts.RedeemRequest{Code: m[1]})
	if err != nil || again.Created || again.Account.UserID != res.Account.UserID || !again.Account.IsAdmin {
		t.Fatalf("the second device: %+v %v", again, err)
	}
	errb.Reset()
	if code := runInvite([]string{"--for-user", "-987654321987"}, &out, &errb); code != 1 || !strings.Contains(errb.String(), "такого пользователя нет") {
		t.Fatalf("--for-user of nobody: %d %s", code, errb.String())
	}
}

func TestRunInviteRefuses(t *testing.T) {
	inviteEnv(t)
	for name, c := range map[string]struct {
		args []string
		env  map[string]string
		exit int
		want string
	}{
		"oidc server":    {nil, map[string]string{"HZ_AUTH": "oidc"}, 1, "HZ_AUTH=local"},
		"no site":        {nil, map[string]string{"PUBLIC_BASE_URL": ""}, 1, "PUBLIC_BASE_URL"},
		"no database":    {nil, map[string]string{"DATABASE_URL": ""}, 1, "DATABASE_URL"},
		"ttl too long":   {[]string{"--ttl", "1000h"}, nil, 1, "--ttl"},
		"ttl too short":  {[]string{"--ttl", "10m"}, nil, 1, "--ttl"},
		"unknown flag":   {[]string{"--everyone"}, nil, 2, "flag provided but not defined"},
		"stray argument": {[]string{"Иван"}, nil, 2, "unexpected arguments"},
	} {
		t.Run(name, func(t *testing.T) {
			for k, v := range c.env {
				t.Setenv(k, v)
			}
			var out, errb bytes.Buffer
			if got := runInvite(c.args, &out, &errb); got != c.exit || !strings.Contains(errb.String(), c.want) || out.Len() != 0 {
				t.Errorf("exit %d (want %d), stderr %q, stdout %q", got, c.exit, errb.String(), out.String())
			}
		})
	}
	// Without HZ_AUTH it works, with a warning that the code needs a local server.
	t.Setenv("HZ_AUTH", "")
	var out, errb bytes.Buffer
	if got := runInvite(nil, &out, &errb); got != 0 || !strings.Contains(errb.String(), "HZ_AUTH=local") || inviteCodeRE.FindString(out.String()) == "" {
		t.Fatalf("no HZ_AUTH: %d %q %q", got, errb.String(), out.String())
	}
}

func TestRuTime(t *testing.T) {
	if got := ruTime(time.Date(2027, 1, 2, 13, 5, 0, 0, time.FixedZone("x", 3600))); got != "2 января 2027, 12:05 UTC" {
		t.Fatalf("ruTime %q", got)
	}
}

// `foodbot sessions` lists the device sessions and, for one person, ends them all: the operator's way to cut
// off a lost phone; `foodbot invite --for-user` lets the person back in.
func TestRunSessions(t *testing.T) {
	store, err := postgres.NewStore(context.Background(), inviteEnv(t))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = store.Close() })
	ctx := context.Background()
	svc := accounts.New(store, nil, accounts.Policy{}, slog.New(slog.NewTextHandler(io.Discard, nil)))
	_, code, err := svc.CreateInvite(ctx, accounts.InviteParams{DisplayName: "Лида"})
	if err != nil {
		t.Fatal(err)
	}
	res, err := svc.RedeemInvite(ctx, accounts.RedeemRequest{Code: code, DeviceName: "iPhone Лиды", Platform: "ios", InstallationID: "inst-lida"})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _, _ = store.DeleteUserData(context.Background(), res.Account.UserID) })
	id := strconv.FormatInt(res.Account.UserID, 10)

	var out, errb bytes.Buffer
	if code := runSessions(nil, &out, &errb); code != 0 || !strings.Contains(out.String(), "iPhone Лиды") || !strings.Contains(out.String(), "открыт") {
		t.Fatalf("the live sessions: %d\n%s%s", code, out.String(), errb.String())
	}
	out.Reset()
	if code := runSessions([]string{"--user", id, "--revoke-all"}, &out, &errb); code != 0 ||
		!strings.Contains(out.String(), "Завершено сеансов пользователя "+id+": 1") || !strings.Contains(out.String(), "foodbot invite --for-user "+id) {
		t.Fatalf("--revoke-all: %d %s %s", code, out.String(), errb.String())
	}
	if _, _, err := svc.ResolveSession(ctx, res.Token); !errors.Is(err, accounts.ErrSessionEnded) {
		t.Fatalf("the session after --revoke-all: %v", err)
	}
	out.Reset()
	if code := runSessions([]string{"--user", id}, &out, &errb); code != 0 || !strings.Contains(out.String(), "завершён") ||
		!strings.Contains(out.String(), "Лида") {
		t.Fatalf("one person's sessions, ended ones too: %d\n%s", code, out.String())
	}
	out.Reset()
	if code := runSessions(nil, &out, &errb); code != 0 || strings.Contains(out.String(), "iPhone Лиды") {
		t.Fatalf("an ended session among the live ones:\n%s", out.String())
	}

	for name, c := range map[string]struct {
		args []string
		env  map[string]string
		exit int
		want string
	}{
		"revoke without a user": {[]string{"--revoke-all"}, nil, 2, "--user"},
		"nobody":                {[]string{"--user", "-987654321987", "--revoke-all"}, nil, 1, "такого пользователя нет"},
		"no database":           {nil, map[string]string{"DATABASE_URL": ""}, 1, "DATABASE_URL"},
		"stray argument":        {[]string{"Лида"}, nil, 2, "unexpected arguments"},
	} {
		t.Run(name, func(t *testing.T) {
			for k, v := range c.env {
				t.Setenv(k, v)
			}
			var out, errb bytes.Buffer
			if got := runSessions(c.args, &out, &errb); got != c.exit || !strings.Contains(errb.String(), c.want) || out.Len() != 0 {
				t.Errorf("exit %d (want %d), stderr %q, stdout %q", got, c.exit, errb.String(), out.String())
			}
		})
	}
}

// The usage names every command.
func TestUsage(t *testing.T) {
	for _, w := range []string{"bot", "api", "invite", "--admin", "DATABASE_URL", "PUBLIC_BASE_URL", "sessions", "--revoke-all"} {
		if !strings.Contains(usage, w) {
			t.Errorf("usage lacks %q", w)
		}
	}
}
