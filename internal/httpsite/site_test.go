package httpsite

import (
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

func newSite(t *testing.T, cfg Config) http.Handler {
	t.Helper()
	if cfg.PublicBaseURL == "" {
		cfg.PublicBaseURL = "https://hvatit.example"
	}
	cfg.Log = slog.New(slog.NewTextHandler(io.Discard, nil))
	h, err := New(cfg)
	if err != nil {
		t.Fatal(err)
	}
	return h
}

func get(t *testing.T, h http.Handler, method, target string) (*http.Response, string) {
	t.Helper()
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(method, target, nil))
	res := rec.Result()
	body, _ := io.ReadAll(res.Body)
	return res, string(body)
}

// External URLs a page may link to (never load from): the app's own scheme is the official app's.
var allowedLinks = regexp.MustCompile(`^(https://www\.anthropic\.com/legal/|https://t\.me/|mailto:|/|#|` +
	regexp.QuoteMeta(DefaultAppScheme+":/link?code=") + `|data:image/svg\+xml,)`)

// selfContained checks a page loads nothing from anywhere and links only where it should.
func selfContained(t *testing.T, name, body string) {
	t.Helper()
	for _, bad := range []string{"<script", "<iframe", "<img", "@import", "<link rel=\"stylesheet\"", "url(http"} {
		if strings.Contains(body, bad) {
			t.Errorf("%s: %q is not allowed on a self-contained page", name, bad)
		}
	}
	for _, m := range regexp.MustCompile(`(?:href|src)="([^"]*)"`).FindAllStringSubmatch(body, -1) {
		if !allowedLinks.MatchString(m[1]) {
			t.Errorf("%s: unexpected link %q", name, m[1])
		}
	}
	if !strings.Contains(body, "prefers-color-scheme:dark") || !strings.Contains(body, `name="viewport"`) {
		t.Errorf("%s: dark theme and the mobile viewport are part of every page", name)
	}
}

// ownerLike is a server like the first one: an OIDC provider, Claude, a bot, voice on its own server,
// web search, its operator, where its data is and how long logs and backups are kept.
func ownerLike() Config {
	return Config{
		TelegramBot: "hvatit_bot", Contact: "food@example.org", OperatorName: "Павел Петров", DataLocation: "Германия",
		AIKind: AIAnthropic, AIName: "Anthropic (Claude)", AuthMode: AuthOIDC, LoginHost: "id.example.org",
		Voice: true, VoiceHost: "whisper.whisper.svc.cluster.local:8000", VoiceSelfHosted: true, WebSearch: true,
		LogRetention: "30 дней", BackupRetention: "до 6 месяцев",
	}
}

// generic is a small self-hosted server: invites, a model of an OpenAI-compatible service, no bot, no
// voice, no web search, nothing about its operator configured.
func generic() Config {
	return Config{
		PublicBaseURL: "https://food.example.net", InstanceName: "Семейный дневник", AIKind: AIOpenAI,
		AIName: "OpenAI-совместимая модель (llm.example.com)", AIHost: "llm.example.com", AuthMode: AuthLocal,
	}
}

func TestPages(t *testing.T) {
	h := newSite(t, ownerLike())
	cases := []struct {
		path string
		want []string
	}{
		{"/", []string{"Хватит жрать", "Записать", "/app", "https://t.me/hvatit_bot", "Apple Health", "1\u2009436 ккал",
			"Голосом и текстом", "получает ИИ — Anthropic (Claude) — только", "на сервере оператора (Германия)", "© ", "Павел Петров"}},
		{"/privacy", []string{
			"Политика конфиденциальности", "имя, имя пользователя, адрес e-mail", "Anthropic", "явного согласия",
			"Apple Health", "Health Connect", "не продаются", "не хранятся в iCloud", "не отправляются в ИИ",
			"(Германия)", "пока вы не удалите аккаунт", "«Настройки» (аватар на экране «Сегодня») → «Удалить аккаунт и данные»", "Запись не хранится",
			"Summary in English", `href="mailto:food@example.org"`, "его оператор — Павел Петров", "id.example.org",
			"Telegram id", "Tavily", "Commercial Terms", "не используются для обучения моделей",
			// Precise about Health: the records stay out of the AI, the numbers computed from them do not.
			"Сами записи из Apple Health и Health Connect", "посчитанные с их помощью числа модель видит", "норма воды",
			"отметка о блокировке", "the Health records themselves are never sent to the AI", "is run by Павел Петров",
			"Учётная запись в сервисе входа — отдельная", "(в том числе расшифрованные из голоса)",
			// The owner's own speech-to-text and their stated periods, as on the page before ADR-0002.
			"расшифровываются в текст на сервере оператора (модель распознавания речи работает там же)",
			"Журналы сервера (без содержимого дневника и фото) — 30 дней.",
			"Резервные копии базы — до 6 месяцев, затем перезаписываются; из них данные не восстанавливают ни для кого, кроме самого сервиса после сбоя.",
			"how long server logs and backups are kept is in section 7", "transcribed on the operator’s server",
		}},
		{"/support", []string{"Поддержка", "Импорт из Telegram", "/app", "15 минут", "food@example.org", "Аккаунт ждёт одобрения",
			"наговорите", "«Настройки» (аватар на экране «Сегодня») → «Удалить аккаунт и данные»"}},
		{"/delete-account", []string{"Удаление аккаунта", "«Удалить аккаунт и данные»", "удерживайте кнопку", "дневник привязанного Telegram-аккаунта тоже", "30 дней",
			"сервер повторяет попытки", "отметку о блокировке", "с того e-mail, что указан в аккаунте", "@hvatit_bot"}},
	}
	for _, c := range cases {
		res, body := get(t, h, http.MethodGet, c.path)
		if res.StatusCode != http.StatusOK || !strings.HasPrefix(res.Header.Get("Content-Type"), "text/html") {
			t.Fatalf("%s: %d %s", c.path, res.StatusCode, res.Header.Get("Content-Type"))
		}
		for _, w := range c.want {
			if !strings.Contains(body, w) {
				t.Errorf("%s: missing %q", c.path, w)
			}
		}
		selfContained(t, c.path, body)
		for _, hdr := range []string{"Content-Security-Policy", "X-Content-Type-Options", "Referrer-Policy", "Strict-Transport-Security"} {
			if res.Header.Get(hdr) == "" {
				t.Errorf("%s: header %s missing", c.path, hdr)
			}
		}
	}

	// Without a configured contact and operator the placeholders show, plainly, without a mailto link.
	_, body := get(t, newSite(t, Config{}), http.MethodGet, "/privacy")
	if !strings.Contains(body, ContactPlaceholder) || !strings.Contains(body, OperatorPlaceholder) || strings.Contains(body, "mailto:") {
		t.Error("the placeholders")
	}
}

// A generic server's pages say what is true of it: its name, its kind of login, its AI service, and nothing
// of the first installation (Keycloak, Claude, Germany, a bot it does not have).
func TestPagesOfAGenericServer(t *testing.T) {
	h := newSite(t, generic())
	for path, want := range map[string][]string{
		"/": {"Семейный дневник", "Как сюда попасть", "K7QM-3XPV-9DNA", "OpenAI-совместимая модель (llm.example.com)", "Текстом",
			"«Семейный дневник» на приложении «Хватит жрать»"},
		"/privacy": {"«Семейный дневник» (food.example.net)", "по приглашению администратора", "в модель ИИ по адресу llm.example.com",
			"по своим условиям; кто его запускает", "OpenAI-compatible model at llm.example.com", OperatorPlaceholder, ContactPlaceholder,
			"Где он расположен, сообщит оператор", "сеансы входа и приглашения", "Open Food Facts",
			"мог закрыть вход с потерянного телефона", "если оператор подключит другой, приложение спросит снова",
			// Retention without stated periods: the criteria, and that the operator tells the period.
			"пока они нужны, чтобы разбираться со сбоями и злоупотреблениями", "Резервные копии базы, если оператор их делает"},
		"/support": {"Свой сервер…", "https://food.example.net", "попросите новый", "приглашению на ваш аккаунт: его делает оператор сервера",
			"Обычное приглашение заведёт новый, пустой дневник", "закрытие доступа завершает входы на всех устройствах"},
		"/delete-account": {"новое приглашение от администратора", "сеансы входа на всех устройствах", "назовите имя в дневнике"},
	} {
		res, body := get(t, h, http.MethodGet, path)
		if res.StatusCode != http.StatusOK {
			t.Fatalf("%s: %d", path, res.StatusCode)
		}
		for _, w := range want {
			if !strings.Contains(body, w) {
				t.Errorf("%s: missing %q", path, w)
			}
		}
		for _, bad := range []string{"Keycloak", "Anthropic", "Claude", "Германи", "/app", "Telegram id", "t.me/", "Tavily",
			"Голос", "из голоса", "hvatit.", "автор", "Аккаунт ждёт одобрения", "e-mail, что указан", "ИИ (OpenAI",
			"инфраструктуры оператора", "30 дней.", "6 месяцев"} {
			if strings.Contains(body, bad) {
				t.Errorf("%s of a generic server mentions %q", path, bad)
			}
		}
		selfContained(t, path, body)
	}
	// An OpenAI-compatible model the operator declares their own (OPENAI_SELF_HOSTED), and a site without HTTPS.
	cfg := generic()
	cfg.PublicBaseURL, cfg.AIHost, cfg.AISelfHosted = "http://192.168.1.10:8080", "ollama:11434", true
	cfg.AIName = "OpenAI-совместимая модель на сервере оператора (ollama:11434)"
	_, body := get(t, newSite(t, cfg), http.MethodGet, "/privacy")
	for _, w := range []string{"которая работает на сервере оператора (ollama:11434)", "не уходят дальше инфраструктуры оператора",
		"Оператор подтверждает", "Этот сервер работает без HTTPS", "on the operator’s own servers"} {
		if !strings.Contains(body, w) {
			t.Errorf("own model, plain HTTP: missing %q", w)
		}
	}
	// Reports from the app (ADR-0006): what they hold and, with FEEDBACK_RETENTION_DAYS, how long the done ones stay.
	if !strings.Contains(body, "Сообщения о проблемах") || strings.Contains(body, "удаляются через") {
		t.Error("the reports paragraph, without a retention period")
	}
	cfg = generic()
	cfg.FeedbackRetentionDays = 180
	_, body = get(t, newSite(t, cfg), http.MethodGet, "/privacy")
	for _, w := range []string{"удаляются через 180 дней после получения", "removed 180 days after they came", "в ИИ они не отправляются"} {
		if !strings.Contains(body, w) {
			t.Errorf("reports retention: missing %q", w)
		}
	}
	if strings.Contains(body, "остаётся в их чатах") {
		t.Error("no Telegram notices on this server, yet the page speaks of their copies")
	}
	// With Telegram notices the page says their copies stay in the administrators' chats (account deletion and
	// retention do not reach Telegram).
	cfg.FeedbackTelegram = true
	_, body = get(t, newSite(t, cfg), http.MethodGet, "/privacy")
	for _, w := range []string{"в приложении и в Telegram", "остаётся в их чатах с ботом", "после получения (кроме копий в Telegram администраторов",
		"сообщения о проблемах (кроме их копий в Telegram администраторов)", "stays in their chats until they delete it"} {
		if !strings.Contains(body, w) {
			t.Errorf("reports with Telegram notices: missing %q", w)
		}
	}
	// Security regression (major): a gateway in the operator's network (LiteLLM, one-api) was taken for the
	// operator's own model by its host name, and the pages promised photos never leave the operator. Without
	// the operator's word the page names the host and promises nothing; the same for speech-to-text.
	cfg = generic()
	cfg.AIHost, cfg.AIName = "litellm:4000", "OpenAI-совместимая модель (litellm:4000)"
	cfg.Voice, cfg.VoiceHost = true, "whisper:8000"
	_, body = get(t, newSite(t, cfg), http.MethodGet, "/privacy")
	for _, w := range []string{"в модель ИИ по адресу litellm:4000", "кто его запускает, каким договором он подключён",
		"сервисом распознавания речи по адресу whisper:8000", "Кто запускает этот сервис и по каким условиям, сообщит оператор",
		"OpenAI-compatible model at litellm:4000", "by the speech-to-text service at whisper:8000"} {
		if !strings.Contains(body, w) {
			t.Errorf("an undeclared gateway: missing %q", w)
		}
	}
	for _, bad := range []string{"инфраструктуры оператора", "работает на сервере оператора", "on the operator’s own", "на сервере оператора (модель"} {
		if strings.Contains(body, bad) {
			t.Errorf("an undeclared gateway is called the operator's own: %q", bad)
		}
	}
	// The declaration is about an OpenAI-compatible model only: Claude is never "the operator's server".
	cfg = ownerLike()
	cfg.AISelfHosted = true
	if _, body = get(t, newSite(t, cfg), http.MethodGet, "/privacy"); strings.Contains(body, "инфраструктуры оператора") {
		t.Error("Claude called the operator's own")
	}
	// A development server says so.
	_, body = get(t, newSite(t, Config{AuthMode: AuthOff, AIKind: AINone}), http.MethodGet, "/privacy")
	for _, w := range []string{"сервер для разработки", "ИИ на этом сервере не подключён", "No AI is connected"} {
		if !strings.Contains(body, w) {
			t.Errorf("dev server: missing %q", w)
		}
	}
	if _, err := New(Config{PublicBaseURL: "https://x.example", AIKind: "gemini"}); err == nil {
		t.Error("an unknown AI kind")
	}
	if _, err := New(Config{PublicBaseURL: "https://x.example", AuthMode: "ldap"}); err == nil {
		t.Error("an unknown auth mode")
	}
}

func TestHealthzAndMethods(t *testing.T) {
	h := newSite(t, Config{})
	res, body := get(t, h, http.MethodGet, "/healthz")
	if res.StatusCode != http.StatusOK || body != "ok\n" || res.Header.Get("Cache-Control") != "no-store" {
		t.Fatalf("healthz: %d %q", res.StatusCode, body)
	}
	if res, body := get(t, h, http.MethodHead, "/"); res.StatusCode != http.StatusOK || body != "" {
		t.Fatalf("HEAD /: %d %d bytes", res.StatusCode, len(body))
	}
	if res, _ := get(t, h, http.MethodPost, "/privacy"); res.StatusCode != http.StatusMethodNotAllowed || res.Header.Get("Allow") == "" {
		t.Fatalf("POST: %d", res.StatusCode)
	}
	res, body = get(t, h, http.MethodGet, "/nope")
	if res.StatusCode != http.StatusNotFound || !strings.Contains(body, "Здесь пусто") || !strings.Contains(body, "noindex") {
		t.Fatalf("404: %d", res.StatusCode)
	}
	selfContained(t, "404", body)
	res, _ = get(t, h, http.MethodGet, "/privacy/")
	if res.StatusCode != http.StatusPermanentRedirect || res.Header.Get("Location") != "/privacy" {
		t.Fatalf("trailing slash: %d %q", res.StatusCode, res.Header.Get("Location"))
	}
	res, _ = get(t, h, http.MethodGet, "/link/?code=HZ7K-3MQ9")
	if res.StatusCode != http.StatusPermanentRedirect || res.Header.Get("Location") != "/link?code=HZ7K-3MQ9" {
		t.Fatalf("trailing slash keeps the query: %d %q", res.StatusCode, res.Header.Get("Location"))
	}
	if res, _ := get(t, newSite(t, Config{PublicBaseURL: "http://localhost:8080"}), http.MethodGet, "/"); res.Header.Get("Strict-Transport-Security") != "" {
		t.Fatal("no HSTS on plain HTTP")
	}
}

func TestLinkPage(t *testing.T) {
	h := newSite(t, Config{TelegramBot: "hvatit_bot"})

	res, body := get(t, h, http.MethodGet, "/link?code=hz7k-3mq9")
	if res.StatusCode != http.StatusOK || res.Header.Get("Cache-Control") != "no-store" {
		t.Fatalf("link: %d %q", res.StatusCode, res.Header.Get("Cache-Control"))
	}
	for _, w := range []string{`<div class="code" aria-label="Ключ">HZ7K-3MQ9</div>`, `href="ru.siriusfrk.hvatit:/link?code=HZ7K-3MQ9"`,
		"Открыть в приложении", "Импорт из Telegram", "15 минут", "noindex"} {
		if !strings.Contains(body, w) {
			t.Errorf("link page: missing %q", w)
		}
	}
	selfContained(t, "link", body)

	// Anything else in the parameter is shown escaped, never as markup and never in a link.
	res, body = get(t, h, http.MethodGet, "/link?code="+urlEscape(`"><script>alert(1)</script>`))
	if res.StatusCode != http.StatusOK || !strings.Contains(body, "Ключ не распознан") {
		t.Fatalf("bad code: %d", res.StatusCode)
	}
	if strings.Contains(body, "<script>") || strings.Contains(body, "ru.siriusfrk.hvatit:") || !strings.Contains(body, "&lt;script&gt;") {
		t.Fatalf("the code must be escaped: %s", body)
	}

	_, body = get(t, h, http.MethodGet, "/link")
	if !strings.Contains(body, "Перенос дневника из Telegram") || strings.Contains(body, "ru.siriusfrk.hvatit:") {
		t.Fatal("no code: instructions only")
	}
}

// Security regression: the bot's link carried the key in the query string, which Envoy logs (and the logs
// are kept for 30 days). Now it is /link#code=…: the page itself has no key, a script pinned by its hash
// in the CSP reads the fragment, and nothing else may run.
func TestLinkPageReadsTheFragment(t *testing.T) {
	h := newSite(t, Config{TelegramBot: "hvatit_bot"})
	res, body := get(t, h, http.MethodGet, "/link")
	m := regexp.MustCompile(`(?s)<script>(.*?)</script>`).FindAllStringSubmatch(body, -1)
	if len(m) != 1 || m[0][1] != linkScript {
		t.Fatalf("the link page must carry exactly its own script: %d found", len(m))
	}
	sum := sha256.Sum256([]byte(m[0][1]))
	csp := res.Header.Get("Content-Security-Policy")
	if !strings.Contains(csp, "script-src 'sha256-"+base64.StdEncoding.EncodeToString(sum[:])+"'") || !strings.Contains(csp, "default-src 'none'") {
		t.Fatalf("the CSP must pin the script by its hash: %q", csp)
	}
	for _, w := range []string{`id="hz-key" hidden`, `id="hz-code"`, `data-scheme="ru.siriusfrk.hvatit"`, `id="hz-nokey"`} {
		if !strings.Contains(body, w) {
			t.Errorf("missing %q", w)
		}
	}
	selfContained(t, "link (fragment)", strings.Replace(body, "<script>"+linkScript+"</script>", "", 1))

	// No other page may run a script: the base policy has no script-src at all.
	res, _ = get(t, h, http.MethodGet, "/privacy")
	if strings.Contains(res.Header.Get("Content-Security-Policy"), "script-src") {
		t.Fatal("only /link may run its script")
	}
}

func urlEscape(s string) string {
	r := strings.NewReplacer(`"`, "%22", "<", "%3C", ">", "%3E", "(", "%28", ")", "%29", "/", "%2F", " ", "%20")
	return r.Replace(s)
}

func TestWellKnown(t *testing.T) {
	h := newSite(t, Config{})
	for _, p := range []string{"/.well-known/apple-app-site-association", "/.well-known/assetlinks.json"} {
		if res, _ := get(t, h, http.MethodGet, p); res.StatusCode != http.StatusNotFound {
			t.Errorf("%s without signing data: %d, want 404", p, res.StatusCode)
		}
	}

	fp := "AB:CD:" + strings.TrimSuffix(strings.Repeat("00:", 30), ":")
	h = newSite(t, Config{AppleTeamID: "ABCDE12345", AndroidCertSHA256: []string{fp}})
	res, body := get(t, h, http.MethodGet, "/.well-known/apple-app-site-association")
	if res.StatusCode != http.StatusOK || res.Header.Get("Content-Type") != "application/json" {
		t.Fatalf("aasa: %d %q", res.StatusCode, res.Header.Get("Content-Type"))
	}
	var aasa struct {
		Applinks struct {
			Apps    []string `json:"apps"`
			Details []struct {
				AppID      string              `json:"appID"`
				AppIDs     []string            `json:"appIDs"`
				Paths      []string            `json:"paths"`
				Components []map[string]string `json:"components"`
			} `json:"details"`
		} `json:"applinks"`
	}
	if err := json.Unmarshal([]byte(body), &aasa); err != nil {
		t.Fatal(err)
	}
	d := aasa.Applinks.Details
	if len(d) != 1 || d[0].AppID != "ABCDE12345.ru.siriusfrk.hvatit" || len(d[0].AppIDs) != 1 || d[0].AppIDs[0] != d[0].AppID ||
		len(d[0].Components) == 0 || d[0].Components[0]["/"] != "/link" || aasa.Applinks.Apps == nil {
		t.Fatalf("aasa %s", body)
	}

	res, body = get(t, h, http.MethodGet, "/.well-known/assetlinks.json")
	if res.StatusCode != http.StatusOK {
		t.Fatalf("assetlinks: %d", res.StatusCode)
	}
	var links []struct {
		Relation []string `json:"relation"`
		Target   struct {
			Namespace    string   `json:"namespace"`
			PackageName  string   `json:"package_name"`
			Fingerprints []string `json:"sha256_cert_fingerprints"`
		} `json:"target"`
	}
	if err := json.Unmarshal([]byte(body), &links); err != nil {
		t.Fatal(err)
	}
	if len(links) != 1 || links[0].Target.PackageName != "ru.siriusfrk.hvatit" || links[0].Target.Namespace != "android_app" ||
		len(links[0].Target.Fingerprints) != 1 || links[0].Target.Fingerprints[0] != fp ||
		links[0].Relation[0] != "delegate_permission/common.handle_all_urls" {
		t.Fatalf("assetlinks %s", body)
	}
}

func TestHelpers(t *testing.T) {
	for n, want := range map[int]string{1: "1 минуту", 2: "2 минуты", 5: "5 минут", 11: "11 минут", 15: "15 минут", 21: "21 минуту", 24: "24 минуты"} {
		if got := minutesRu(n); got != want {
			t.Errorf("minutesRu(%d) = %q, want %q", n, got, want)
		}
	}
	for in, want := range map[string]string{"food@example.org": "mailto:food@example.org", "напишите в бот": "", "a@": "", "x <y@z>": ""} {
		if got := string(mailtoOf(in)); got != want {
			t.Errorf("mailtoOf(%q) = %q, want %q", in, got, want)
		}
	}
	if got := cutRunes(strings.Repeat("я", 50), 40); got != strings.Repeat("я", 40)+"…" {
		t.Errorf("cutRunes %q", got)
	}
}

// /join#code=…: the code stays in the fragment; the page carries exactly its own script, pinned in the CSP,
// and the server and the app's scheme the script needs.
func TestJoinPage(t *testing.T) {
	h := newSite(t, generic())
	res, body := get(t, h, http.MethodGet, "/join")
	if res.StatusCode != http.StatusOK || res.Header.Get("Cache-Control") != "no-store" {
		t.Fatalf("join: %d %q", res.StatusCode, res.Header.Get("Cache-Control"))
	}
	m := regexp.MustCompile(`(?s)<script>(.*?)</script>`).FindAllStringSubmatch(body, -1)
	if len(m) != 1 || m[0][1] != joinScript {
		t.Fatalf("the join page must carry exactly its own script: %d found", len(m))
	}
	sum := sha256.Sum256([]byte(joinScript))
	if csp := res.Header.Get("Content-Security-Policy"); !strings.Contains(csp, "script-src 'sha256-"+base64.StdEncoding.EncodeToString(sum[:])+"'") ||
		!strings.Contains(csp, "default-src 'none'") {
		t.Fatalf("the CSP must pin the script by its hash: %q", csp)
	}
	for _, w := range []string{`id="hz-key" hidden`, `id="hz-code"`, `data-scheme="ru.siriusfrk.hvatit"`, `data-server="https://food.example.net"`,
		`id="hz-nokey"`, "Вход по приглашению", "«Семейный дневник»", "Свой сервер…", "noindex"} {
		if !strings.Contains(body, w) {
			t.Errorf("missing %q", w)
		}
	}
	selfContained(t, "join", strings.Replace(body, "<script>"+joinScript+"</script>", "", 1))

	// Whatever comes in the query is never put into the page by the server.
	_, body = get(t, h, http.MethodGet, "/join?code="+urlEscape(`"><script>alert(1)</script>`))
	if strings.Contains(body, "alert(1)") || strings.Count(body, "<script>") != 1 {
		t.Fatal("the query must not reach the page")
	}
	if res, _ := get(t, h, http.MethodGet, "/join/"); res.StatusCode != http.StatusPermanentRedirect || res.Header.Get("Location") != "/join" {
		t.Fatalf("trailing slash: %d %q", res.StatusCode, res.Header.Get("Location"))
	}

	// A server with an identity provider has no invites: the page says how to get in, and runs nothing.
	_, body = get(t, newSite(t, ownerLike()), http.MethodGet, "/join")
	if strings.Contains(body, "<script") || strings.Contains(body, "hz-open") || !strings.Contains(body, "Приглашения здесь не нужны") ||
		!strings.Contains(body, "id.example.org") {
		t.Fatalf("join without invites: %s", body)
	}
}

// The two scripts, run for real (with node, when it is installed) against a stand-in of the page: a good
// code fills in the code and the button, anything else leaves the instructions.
func TestPageScripts(t *testing.T) {
	node, err := exec.LookPath("node")
	if err != nil {
		t.Skip("node is not installed")
	}
	harness := `const fs = require("fs");
const [script, hash, search] = [fs.readFileSync(process.argv[2], "utf8"), process.argv[3], process.argv[4]];
const els = {};
for (const id of ["hz-key", "hz-nokey", "hz-code", "hz-open"]) els[id] = {hidden: id === "hz-key", textContent: "", href: "#"};
els["hz-open"].getAttribute = (n) => ({"data-scheme": "ru.siriusfrk.hvatit", "data-server": "https://food.example.net"})[n];
globalThis.location = {hash, search};
globalThis.document = {getElementById: (id) => els[id]};
eval(script);
console.log(JSON.stringify({code: els["hz-code"].textContent, href: els["hz-open"].href, shown: !els["hz-key"].hidden, hidden: els["hz-nokey"].hidden}));`
	dir := t.TempDir()
	hp := filepath.Join(dir, "harness.js")
	if err := os.WriteFile(hp, []byte(harness), 0o600); err != nil {
		t.Fatal(err)
	}
	run := func(script, hash, search string) map[string]any {
		t.Helper()
		sp := filepath.Join(dir, "script.js")
		if err := os.WriteFile(sp, []byte(script), 0o600); err != nil {
			t.Fatal(err)
		}
		out, err := exec.Command(node, hp, sp, hash, search).CombinedOutput()
		if err != nil {
			t.Fatalf("node: %v\n%s", err, out)
		}
		var got map[string]any
		if err := json.Unmarshal(out, &got); err != nil {
			t.Fatalf("node said %s", out)
		}
		return got
	}
	const server = "https%3A%2F%2Ffood.example.net"
	for _, c := range []struct {
		script, hash, search, code, href string
	}{
		{joinScript, "#code=k7qm-3xpv-9dna", "", "K7QM-3XPV-9DNA", "ru.siriusfrk.hvatit:/join?server=" + server + "&code=K7QM-3XPV-9DNA"},
		{joinScript, "#code=K7QM%203XPV%209DNA", "", "K7QM-3XPV-9DNA", "ru.siriusfrk.hvatit:/join?server=" + server + "&code=K7QM-3XPV-9DNA"},
		{joinScript, "#code=O1IL-0000-0000", "", "0111-0000-0000", "ru.siriusfrk.hvatit:/join?server=" + server + "&code=0111-0000-0000"},
		{joinScript, "", "?code=K7QM3XPV9DNA", "K7QM-3XPV-9DNA", "ru.siriusfrk.hvatit:/join?server=" + server + "&code=K7QM-3XPV-9DNA"},
		{joinScript, "#code=K7QM-3XPV", "", "", "#"},
		{joinScript, "#code=K7QM-3XPV-9DNU", "", "", "#"},
		{joinScript, "#code=%E0%A4%A", "", "", "#"},
		{joinScript, "", "", "", "#"},
		{linkScript, "#code=hz7k-3mq9", "", "HZ7K-3MQ9", "ru.siriusfrk.hvatit:/link?code=HZ7K-3MQ9"},
		{linkScript, "#code=K7QM-3XPV-9DNA", "", "", "#"},
	} {
		got := run(c.script, c.hash, c.search)
		if got["code"] != c.code || got["href"] != c.href || got["shown"] != (c.code != "") || got["hidden"] != (c.code != "") {
			t.Errorf("hash %q search %q: %v, want code %q href %q", c.hash, c.search, got, c.code, c.href)
		}
	}
}

// PAGES_DIR: an operator's own template replaces the embedded page of the same name; a broken one stops
// the start instead of a visitor's request.
func TestPagesDir(t *testing.T) {
	dir := t.TempDir()
	write := func(name, body string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(dir, name), []byte(body), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	write("privacy.tmpl", `{{define "privacy"}}{{template "head" .}}<h1>Наша политика</h1><p>Оператор: {{.Operator}}.</p>{{template "foot" .}}{{end}}`)
	cfg := ownerLike()
	cfg.PagesDir = dir
	h := newSite(t, cfg)
	if _, body := get(t, h, http.MethodGet, "/privacy"); !strings.Contains(body, "Наша политика") || !strings.Contains(body, "Оператор: Павел Петров.") ||
		strings.Contains(body, "Summary in English") {
		t.Fatalf("the override: %s", body)
	}
	if _, body := get(t, h, http.MethodGet, "/support"); !strings.Contains(body, "Частые вопросы") {
		t.Fatal("the other pages stay embedded")
	}

	for name, body := range map[string]string{
		"a template that does not run":   `{{define "privacy"}}{{.NoSuchField}}{{end}}`,
		"a template that does not parse": `{{define "privacy"}}{{if}}{{end}}`,
	} {
		write("privacy.tmpl", body)
		cfg.Log = slog.New(slog.NewTextHandler(io.Discard, nil))
		if _, err := New(cfg); err == nil {
			t.Errorf("%s: accepted", name)
		}
	}
	cfg.PagesDir = t.TempDir()
	if _, err := New(cfg); err == nil || !strings.Contains(err.Error(), "no *.tmpl") {
		t.Errorf("an empty PAGES_DIR: %v", err)
	}
}

func TestBeta(t *testing.T) {
	if res, _ := get(t, newSite(t, Config{}), http.MethodGet, "/beta"); res.StatusCode != http.StatusNotFound {
		t.Errorf("without install links: %d, want 404", res.StatusCode)
	}
	const ios, droid, group = "https://testflight.apple.com/join/AbCd", "https://play.google.com/apps/testing/x.y", "https://groups.google.com/g/testers"
	res, body := get(t, newSite(t, Config{IOSAppURL: ios, AndroidAppURL: droid, AndroidTestersURL: group}), http.MethodGet, "/beta")
	if res.StatusCode != http.StatusOK {
		t.Fatalf("status %d", res.StatusCode)
	}
	for _, want := range []string{`href="` + ios + `"`, `href="` + droid + `"`, `href="` + group + `"`, "доступ открывается сразу"} {
		if !strings.Contains(body, want) {
			t.Errorf("no %s in the page", want)
		}
	}
	_, body = get(t, newSite(t, Config{IOSAppURL: ios, AuthMode: AuthLocal}), http.MethodGet, "/beta")
	if strings.Contains(body, "Android</h3>") || strings.Contains(body, "доступ открывается сразу") {
		t.Error("a page with only iOS of a server with invites says more than it has")
	}
}
