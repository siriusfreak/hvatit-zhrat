// Package httpsite is the web side of `foodbot api` on HTTP_ADDR (docs/app/ADR-0001-app.md; ADR-0002): /healthz,
// a landing page, the privacy policy, support, how to delete an account (the stores want all three on the
// web), the page behind the import link the bot hands out (/link#code=…), the page behind an invite
// (/join#code=…), and the association files of Universal Links and App Links under /.well-known.
//
// The pages speak for the server they run on: its name (INSTANCE_NAME), who runs it (SITE_OPERATOR_NAME),
// how to reach them (SUPPORT_CONTACT), where the data is (DATA_LOCATION), and what it is made of — the AI
// that recognises photos, the way people sign in, voice, web search, a Telegram bot — all from the
// configuration (Config). An operator may replace any page with a template of their own (PAGES_DIR).
//
// Every page is self-contained HTML and CSS: no fonts, images or styles from anywhere else, light and dark
// by prefers-color-scheme, readable on a phone. The only scripts are /link's and /join's own, inline and
// pinned by their hashes in the Content-Security-Policy: they read the key or the invite code from the URL
// fragment, which browsers never send, so it stays out of the server's and the proxy's access logs.
package httpsite

import (
	"bytes"
	"crypto/sha256"
	"embed"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"html/template"
	"io"
	"log/slog"
	"net/http"
	"net/url"
	"path/filepath"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
)

// Identifiers of the app (ADR-0001, A17).
const (
	DefaultBundleID  = "ru.siriusfrk.hvatit"
	DefaultAppScheme = "ru.siriusfrk.hvatit"
)

// DefaultInstanceName is what the pages call a server without INSTANCE_NAME.
const DefaultInstanceName = "Хватит жрать"

// policyUpdated is the date of the last change of the privacy policy, shown on the page.
const policyUpdated = "29 декабря 2026"

// Placeholders stand where the operator's details go until they are configured: visible on purpose, so an
// operator who forgot them sees it on their own pages.
const (
	ContactPlaceholder  = "[контакт оператора не указан — SUPPORT_CONTACT]"
	OperatorPlaceholder = "[оператор не указан — SITE_OPERATOR_NAME]"
)

// The kinds of AI (Config.AIKind) and of login (Config.AuthMode) the pages describe.
const (
	AIAnthropic = "anthropic"
	AIOpenAI    = "openai"
	AINone      = "none"

	AuthOIDC  = "oidc"
	AuthLocal = "local"
	AuthOff   = "off"
)

// Config of the site.
type Config struct {
	PublicBaseURL     string   // e.g. https://food.example.org, no trailing slash
	AppleTeamID       string   // "" = /.well-known/apple-app-site-association answers 404
	AndroidCertSHA256 []string // "" = /.well-known/assetlinks.json answers 404; colon form AB:CD:…
	BundleID          string   // iOS bundle id; default ru.siriusfrk.hvatit
	AndroidPackages   []string // Android applicationIds; default [BundleID]
	AppScheme         string   // the app's URL scheme; default ru.siriusfrk.hvatit
	TelegramBot       string   // the bot's username without @; "" = no bot on this server

	InstanceName string // INSTANCE_NAME; "" = DefaultInstanceName
	OperatorName string // SITE_OPERATOR_NAME; "" = OperatorPlaceholder
	Contact      string // SUPPORT_CONTACT, e.g. an e-mail address; "" = ContactPlaceholder
	DataLocation string // DATA_LOCATION, e.g. «Германия»; "" = not stated

	// The AI that recognises photos and texts: AIAnthropic (the default), AIOpenAI or AINone (a fake agent);
	// AIName says it for people («Anthropic (Claude)»), AIHost is the host(s) an OpenAI-compatible model is
	// reached at, and AISelfHosted is the operator's word (OPENAI_SELF_HOSTED) that it runs on their own
	// servers: only then do the pages say photos and texts stay there. Nothing is guessed from a host name.
	AIKind       string
	AIName       string
	AIHost       string
	AISelfHosted bool
	// AuthMode is how people sign in: AuthOIDC (the default), AuthLocal or AuthOff; LoginHost is the host of
	// the OIDC provider.
	AuthMode  string
	LoginHost string
	// Voice input is on; VoiceHost is the host of the speech-to-text service, VoiceSelfHosted the operator's
	// word (WHISPER_SELF_HOSTED) that it runs on their own servers.
	Voice           bool
	VoiceHost       string
	VoiceSelfHosted bool
	WebSearch       bool // receipt enrichment may search the web (Tavily)
	// How long logs and backups are kept (LOG_RETENTION, BACKUP_RETENTION, e.g. «30 дней»); "" = the
	// privacy policy states the criteria instead.
	LogRetention    string
	BackupRetention string
	// FeedbackRetentionDays: reports marked done are removed this many days after they came (FEEDBACK_RETENTION_DAYS);
	// 0 = kept until the account is deleted.
	FeedbackRetentionDays int
	// FeedbackTelegram: new reports are also sent to the administrators in Telegram (a bot token and
	// TELEGRAM_ADMIN_USERS); those copies stay in their chats, and the privacy policy says so.
	FeedbackTelegram bool

	// IOSAppURL, AndroidAppURL and AndroidTestersURL are the install links of /beta (IOS_APP_URL, ANDROID_APP_URL,
	// ANDROID_TESTERS_URL); without the first two the page answers 404.
	IOSAppURL         string
	AndroidAppURL     string
	AndroidTestersURL string

	// PagesDir holds *.tmpl that replace the embedded templates of the same name ("" = none).
	PagesDir string
	Log      *slog.Logger
}

//go:embed templates/*.tmpl
var templateFS embed.FS

// pages are the templates the site executes; every one must be defined (an override may replace any).
var pages = []string{"index", "privacy", "support", "delete", "link", "join", "beta", "notfound"}

// pageData is what every template gets.
type pageData struct {
	Title       string
	Description string
	Page        string // which page: index, privacy, support, delete, link, join, beta, notfound
	Base        string // PUBLIC_BASE_URL
	Host        string // its host, for people
	HTTPS       bool
	Bot         string
	BotURL      string
	Contact     string
	ContactMail template.URL // mailto: link when Contact is an e-mail address
	Updated     string
	NoIndex     bool
	Year        int

	Instance    string // INSTANCE_NAME
	CustomName  bool   // Instance is not the app's own name
	Operator    string // SITE_OPERATOR_NAME or OperatorPlaceholder
	OperatorSet bool
	Location    string // DATA_LOCATION; "" = not stated
	AIKind      string
	AIName      string
	AIHost      string
	AIOwn       bool // AISelfHosted
	AuthMode    string
	LoginHost   string
	Voice       bool
	VoiceHost   string
	VoiceOwn    bool // VoiceSelfHosted
	WebSearch   bool
	LogsKept    string // LOG_RETENTION; "" = the criteria
	BackupsKept string // BACKUP_RETENTION; "" = the criteria
	// FeedbackKept, FeedbackKeptEN: how long a report marked done is kept («180 дней», "180 days"); "" = until
	// the account is deleted.
	FeedbackKept   string
	FeedbackKeptEN string
	FeedbackTG     bool // Config.FeedbackTelegram

	// The link page.
	Code       string       // a valid key, formatted XXXX-XXXX
	Raw        string       // what came in the link when it is not a key (shown escaped, cut short)
	AppURL     template.URL // ru.siriusfrk.hvatit:/link?code=XXXX-XXXX; built from a validated key only
	TTL        string
	AppScheme  string      // the app's URL scheme, for the scripts
	LinkScript template.JS // linkScript

	// The install page.
	IOSURL          string
	AndroidURL      string
	AndroidGroupURL string

	// The join page.
	JoinScript template.JS // joinScript
}

// linkScript shows the import key of a link /link#code=XXXX-XXXX (the bot's form since the key left the
// query string): it reads the fragment, accepts only 8 characters of Crockford's alphabet (spaces, dashes
// and case ignored, O as 0, I and L as 1), and fills in the key and the button into the app. Anything else
// leaves the instructions alone. It is static: the CSP pins its hash (linkCSP).
const linkScript = `(function(){var a="0123456789ABCDEFGHJKMNPQRSTVWXYZ",h=location.hash.slice(1),m=/(?:^|&)code=([^&]*)/.exec(h),r=m?m[1]:h;` +
	`try{r=decodeURIComponent(r)}catch(e){return}` +
	`r=r.toUpperCase().replace(/[\s\-  –—]/g,"").replace(/O/g,"0").replace(/[IL]/g,"1");` +
	`if(r.length!==8)return;for(var i=0;i<8;i++){if(a.indexOf(r.charAt(i))<0)return}` +
	`var k=r.slice(0,4)+"-"+r.slice(4),b=document.getElementById("hz-open");` +
	`document.getElementById("hz-code").textContent=k;b.href=b.getAttribute("data-scheme")+":/link?code="+k;` +
	`document.getElementById("hz-key").hidden=false;document.getElementById("hz-nokey").hidden=true})();`

// joinScript shows the code of an invite link /join#code=XXXX-XXXX-XXXX (ADR-0002): it reads the fragment
// (or, for a link someone retyped, the query), accepts only 12 characters of Crockford's alphabet, and
// fills in the code and the button ru.siriusfrk.hvatit:/join?server=<this server>&code=…, which opens the
// app's login with this server and the code. The server comes from the page (PUBLIC_BASE_URL), not from
// the address bar. Static, pinned by its hash (joinCSP).
const joinScript = `(function(){var a="0123456789ABCDEFGHJKMNPQRSTVWXYZ",h=location.hash.slice(1)+"&"+location.search.slice(1),` +
	`m=/(?:^|&)code=([^&]*)/.exec(h);if(!m)return;var r=m[1];try{r=decodeURIComponent(r)}catch(e){return}` +
	`r=r.toUpperCase().replace(/[\s\-\u00a0\u2009\u2013\u2014]/g,"").replace(/O/g,"0").replace(/[IL]/g,"1");` +
	`if(r.length!==12)return;for(var i=0;i<12;i++){if(a.indexOf(r.charAt(i))<0)return}` +
	`var k=r.slice(0,4)+"-"+r.slice(4,8)+"-"+r.slice(8),b=document.getElementById("hz-open");` +
	`document.getElementById("hz-code").textContent=k;` +
	`b.href=b.getAttribute("data-scheme")+":/join?server="+encodeURIComponent(b.getAttribute("data-server"))+"&code="+k;` +
	`document.getElementById("hz-key").hidden=false;document.getElementById("hz-nokey").hidden=true})();`

// basePolicy is the Content-Security-Policy of every answer; linkCSP and joinCSP add their page's script
// by its hash.
const basePolicy = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"

func scriptCSP(script string) string {
	sum := sha256.Sum256([]byte(script))
	return basePolicy + "; script-src 'sha256-" + base64.StdEncoding.EncodeToString(sum[:]) + "'"
}

var (
	linkCSP = scriptCSP(linkScript)
	joinCSP = scriptCSP(joinScript)
)

type site struct {
	cfg        Config
	tmpl       *template.Template
	aasa       []byte // nil = 404
	assetlinks []byte // nil = 404
	log        *slog.Logger
	hsts       bool
	host       string
}

// New builds the site's handler. Templates of Config.PagesDir replace the embedded ones of the same name;
// every page is rendered once here, so a broken template stops the start instead of a visitor's request.
func New(cfg Config) (http.Handler, error) {
	cfg.PublicBaseURL = strings.TrimRight(cfg.PublicBaseURL, "/")
	if cfg.BundleID == "" {
		cfg.BundleID = DefaultBundleID
	}
	if len(cfg.AndroidPackages) == 0 {
		cfg.AndroidPackages = []string{cfg.BundleID}
	}
	if cfg.AppScheme == "" {
		cfg.AppScheme = DefaultAppScheme
	}
	if cfg.Log == nil {
		cfg.Log = slog.Default()
	}
	if strings.TrimSpace(cfg.Contact) == "" {
		cfg.Contact = ContactPlaceholder
	}
	if strings.TrimSpace(cfg.InstanceName) == "" {
		cfg.InstanceName = DefaultInstanceName
	}
	switch cfg.AIKind {
	case "":
		cfg.AIKind = AIAnthropic
	case AIAnthropic, AIOpenAI, AINone:
	default:
		return nil, fmt.Errorf("httpsite: unknown AI kind %q", cfg.AIKind)
	}
	if cfg.AIName == "" && cfg.AIKind == AIAnthropic {
		cfg.AIName = "Anthropic (Claude)"
	}
	switch cfg.AuthMode {
	case "":
		cfg.AuthMode = AuthOIDC
	case AuthOIDC, AuthLocal, AuthOff:
	default:
		return nil, fmt.Errorf("httpsite: unknown auth mode %q", cfg.AuthMode)
	}
	tmpl, err := loadTemplates(cfg.PagesDir)
	if err != nil {
		return nil, err
	}
	s := &site{cfg: cfg, tmpl: tmpl, log: cfg.Log, hsts: strings.HasPrefix(cfg.PublicBaseURL, "https://")}
	if u, err := url.Parse(cfg.PublicBaseURL); err == nil {
		s.host = u.Host
	}
	if cfg.AppleTeamID != "" {
		if s.aasa, err = appleAppSiteAssociation(cfg.AppleTeamID, cfg.BundleID); err != nil {
			return nil, err
		}
	}
	if len(cfg.AndroidCertSHA256) > 0 {
		if s.assetlinks, err = assetLinks(cfg.AndroidPackages, cfg.AndroidCertSHA256); err != nil {
			return nil, err
		}
	}
	if err := s.check(); err != nil {
		return nil, err
	}

	name := cfg.InstanceName
	mux := http.NewServeMux()
	mux.HandleFunc("GET /healthz", s.healthz)
	mux.HandleFunc("GET /{$}", s.static("index", "«"+name+"» — дневник питания, который ведёт себя сам",
		"Фото еды превращаются в записи дневника сами: приложение считает калории и БЖУ, вам остаётся нажать «Записать»."))
	mux.HandleFunc("GET /privacy", s.static("privacy", "Политика конфиденциальности — «"+name+"»",
		"Какие данные собирает приложение «Хватит жрать» на этом сервере, зачем, где они хранятся и как их удалить."))
	mux.HandleFunc("GET /support", s.static("support", "Поддержка — «"+name+"»",
		"Ответы на частые вопросы и как связаться с оператором сервера «"+name+"»."))
	mux.HandleFunc("GET /delete-account", s.static("delete", "Удаление аккаунта — «"+name+"»",
		"Как удалить аккаунт и все данные приложения «Хватит жрать» на этом сервере."))
	if cfg.IOSAppURL != "" || cfg.AndroidAppURL != "" {
		mux.HandleFunc("GET /beta", s.static("beta", "Установить «Хватит жрать»",
			"Бета-версия дневника питания по фото для iPhone и Android."))
	}
	mux.HandleFunc("GET /link", s.link)
	mux.HandleFunc("GET /join", s.join)
	mux.HandleFunc("GET /.well-known/apple-app-site-association", s.wellKnown(func() []byte { return s.aasa }))
	mux.HandleFunc("GET /.well-known/assetlinks.json", s.wellKnown(func() []byte { return s.assetlinks }))
	mux.HandleFunc("/", s.fallback)
	return s.secure(mux), nil
}

// loadTemplates parses the embedded pages and then the overrides of dir.
func loadTemplates(dir string) (*template.Template, error) {
	t, err := template.New("").ParseFS(templateFS, "templates/*.tmpl")
	if err != nil {
		return nil, fmt.Errorf("httpsite: embedded templates: %w", err)
	}
	if dir == "" {
		return t, nil
	}
	files, err := filepath.Glob(filepath.Join(dir, "*.tmpl"))
	if err != nil {
		return nil, fmt.Errorf("httpsite: PAGES_DIR %q: %w", dir, err)
	}
	if len(files) == 0 {
		return nil, fmt.Errorf("httpsite: PAGES_DIR %q has no *.tmpl files", dir)
	}
	if t, err = t.ParseFiles(files...); err != nil {
		return nil, fmt.Errorf("httpsite: PAGES_DIR %q: %w", dir, err)
	}
	return t, nil
}

// check renders every page once with this configuration: a template that does not parse or does not run
// is an error at the start.
func (s *site) check() error {
	for _, page := range pages {
		if s.tmpl.Lookup(page) == nil {
			return fmt.Errorf("httpsite: no template %q", page)
		}
		d := s.data(page, page, "")
		d.LinkScript, d.JoinScript, d.AppScheme = template.JS(linkScript), template.JS(joinScript), s.cfg.AppScheme
		if err := s.tmpl.ExecuteTemplate(io.Discard, page, d); err != nil {
			return fmt.Errorf("httpsite: page %q: %w", page, err)
		}
	}
	return nil
}

// secure sets the headers every answer carries: nothing may be loaded from elsewhere, no framing, no
// referrer (the import key and the invite code travel in the URLs of /link and /join).
func (s *site) secure(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		h := w.Header()
		h.Set("Content-Security-Policy", basePolicy)
		h.Set("X-Content-Type-Options", "nosniff")
		h.Set("Referrer-Policy", "no-referrer")
		h.Set("X-Frame-Options", "DENY")
		h.Set("Permissions-Policy", "camera=(), microphone=(), geolocation=(), interest-cohort=()")
		if s.hsts {
			h.Set("Strict-Transport-Security", "max-age=31536000")
		}
		next.ServeHTTP(w, r)
	})
}

func (s *site) healthz(w http.ResponseWriter, _ *http.Request) {
	w.Header().Set("Content-Type", "text/plain; charset=utf-8")
	w.Header().Set("Cache-Control", "no-store")
	_, _ = w.Write([]byte("ok\n"))
}

func (s *site) data(page, title, description string) pageData {
	c := s.cfg
	operator := strings.TrimSpace(c.OperatorName)
	d := pageData{
		Title: title, Description: description, Page: page, Base: c.PublicBaseURL, Host: s.host, HTTPS: s.hsts,
		Bot: c.TelegramBot, Contact: c.Contact, ContactMail: mailtoOf(c.Contact), Updated: policyUpdated, Year: time.Now().Year(),
		TTL:      minutesRu(int(accounts.LinkCodeTTL / time.Minute)),
		Instance: c.InstanceName, CustomName: c.InstanceName != DefaultInstanceName,
		Operator: operator, OperatorSet: operator != "", Location: strings.TrimSpace(c.DataLocation),
		AIKind: c.AIKind, AIName: c.AIName, AIHost: c.AIHost, AIOwn: c.AISelfHosted && c.AIKind == AIOpenAI,
		AuthMode: c.AuthMode, LoginHost: c.LoginHost,
		Voice: c.Voice, VoiceHost: c.VoiceHost, VoiceOwn: c.VoiceSelfHosted, WebSearch: c.WebSearch,
		LogsKept: strings.TrimSpace(c.LogRetention), BackupsKept: strings.TrimSpace(c.BackupRetention),
		FeedbackTG: c.FeedbackTelegram,
		IOSURL:     c.IOSAppURL, AndroidURL: c.AndroidAppURL, AndroidGroupURL: c.AndroidTestersURL,
	}
	if c.FeedbackRetentionDays > 0 {
		d.FeedbackKept = strings.ReplaceAll(i18n.RU.Days(c.FeedbackRetentionDays), "\u00A0", " ")
		d.FeedbackKeptEN = strings.ReplaceAll(i18n.EN.Days(c.FeedbackRetentionDays), "\u00A0", " ")
	}
	if operator == "" {
		d.Operator = OperatorPlaceholder
	}
	if c.TelegramBot != "" {
		d.BotURL = "https://t.me/" + url.PathEscape(c.TelegramBot)
	}
	return d
}

// static serves a page that depends on nothing but the configuration.
func (s *site) static(page, title, description string) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Cache-Control", "public, max-age=300")
		s.render(w, r, http.StatusOK, page, s.data(page, title, description))
	}
}

// link is the page behind https://…/link#code=XXXX-XXXX: when the app is installed, Universal Links and
// App Links open it without this page; here the person gets the key big, a button into the app and what
// to do without it. The key comes in the fragment, which only the page's script sees (linkScript); the
// older form /link?code=… (links handed out before, alive for 15 minutes) is still rendered here.
func (s *site) link(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("Content-Security-Policy", linkCSP)
	d := s.data("link", "Ключ для приложения — «"+s.cfg.InstanceName+"»", "Ключ, чтобы перенести дневник из Telegram в приложение.")
	d.NoIndex = true
	d.AppScheme = s.cfg.AppScheme
	d.LinkScript = template.JS(linkScript)
	raw := strings.TrimSpace(r.URL.Query().Get("code"))
	if norm, ok := accounts.NormalizeCode(raw); ok {
		d.Code = accounts.FormatCode(norm)
		// Only a validated key goes into the href: 8 characters of Crockford's alphabet and a dash.
		d.AppURL = template.URL(s.cfg.AppScheme + ":/link?code=" + url.QueryEscape(d.Code))
	} else if raw != "" {
		d.Raw = cutRunes(raw, 40)
	}
	s.render(w, r, http.StatusOK, "link", d)
}

// join is the page behind an invite, https://…/join#code=XXXX-XXXX-XXXX (ADR-0002): the code big, a button
// that opens the app's login with this server and the code, and what to do without it. The code is read by
// the page's script only (joinScript), never by the server. A server without invites explains how one gets
// in there instead.
func (s *site) join(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("Content-Security-Policy", joinCSP)
	d := s.data("join", "Приглашение — «"+s.cfg.InstanceName+"»", "Приглашение в дневник питания на этом сервере.")
	d.NoIndex = true
	d.AppScheme = s.cfg.AppScheme
	d.JoinScript = template.JS(joinScript)
	s.render(w, r, http.StatusOK, "join", d)
}

// wellKnown serves an association file, or 404 while the signing data is not configured.
func (s *site) wellKnown(body func() []byte) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		b := body()
		if b == nil {
			s.notFound(w, r)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		w.Header().Set("Cache-Control", "public, max-age=3600")
		_, _ = w.Write(b)
	}
}

// canonical are the pages whose path with a trailing slash redirects to the page.
var canonical = map[string]bool{"/privacy": true, "/support": true, "/delete-account": true, "/link": true, "/join": true, "/healthz": true}

func (s *site) fallback(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		w.Header().Set("Allow", "GET, HEAD")
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	if p := strings.TrimSuffix(r.URL.Path, "/"); p != r.URL.Path && canonical[p] {
		target := p
		if r.URL.RawQuery != "" {
			target += "?" + r.URL.RawQuery
		}
		http.Redirect(w, r, target, http.StatusPermanentRedirect)
		return
	}
	s.notFound(w, r)
}

func (s *site) notFound(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	d := s.data("notfound", "Страница не найдена — «"+s.cfg.InstanceName+"»", "")
	d.NoIndex = true
	s.render(w, r, http.StatusNotFound, "notfound", d)
}

func (s *site) render(w http.ResponseWriter, r *http.Request, code int, page string, d pageData) {
	var buf bytes.Buffer
	if err := s.tmpl.ExecuteTemplate(&buf, page, d); err != nil {
		s.log.ErrorContext(r.Context(), "httpsite: render", "page", page, "err", err)
		http.Error(w, "внутренняя ошибка", http.StatusInternalServerError)
		return
	}
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Header().Set("Content-Length", strconv.Itoa(buf.Len()))
	w.WriteHeader(code)
	if r.Method != http.MethodHead {
		_, _ = w.Write(buf.Bytes())
	}
}

// appleAppSiteAssociation lets iOS open https://…/link?code=… in the app (Universal Links). Both the iOS
// 13+ form (appIDs, components) and the older one (appID, paths) are given.
func appleAppSiteAssociation(teamID, bundleID string) ([]byte, error) {
	appID := teamID + "." + bundleID
	doc := map[string]any{
		"applinks": map[string]any{
			"apps": []string{},
			"details": []map[string]any{{
				"appID":  appID,
				"appIDs": []string{appID},
				"paths":  []string{"/link", "/link/*"},
				"components": []map[string]string{
					{"/": "/link", "comment": "the Telegram import key from the bot's /app"},
					{"/": "/link/*"},
				},
			}},
		},
	}
	b, err := json.Marshal(doc)
	if err != nil {
		return nil, fmt.Errorf("apple-app-site-association: %w", err)
	}
	return b, nil
}

// assetLinks lets Android open https://… links in the app (App Links, android:autoVerify).
func assetLinks(packages, fingerprints []string) ([]byte, error) {
	var doc []map[string]any
	for _, p := range packages {
		doc = append(doc, map[string]any{
			"relation": []string{"delegate_permission/common.handle_all_urls"},
			"target": map[string]any{
				"namespace":                "android_app",
				"package_name":             p,
				"sha256_cert_fingerprints": fingerprints,
			},
		})
	}
	b, err := json.Marshal(doc)
	if err != nil {
		return nil, fmt.Errorf("assetlinks.json: %w", err)
	}
	return b, nil
}

// mailtoOf links a contact that is a plain e-mail address.
func mailtoOf(contact string) template.URL {
	c := strings.TrimSpace(contact)
	at := strings.IndexByte(c, '@')
	if at <= 0 || at == len(c)-1 || strings.ContainsAny(c, " <>\"'[]()") {
		return ""
	}
	return template.URL("mailto:" + url.PathEscape(c[:at]) + "@" + url.PathEscape(c[at+1:]))
}

func cutRunes(s string, n int) string {
	if utf8.RuneCountInString(s) <= n {
		return s
	}
	return string([]rune(s)[:n]) + "…"
}

// minutesRu says "15 минут", "1 минуту", "3 минуты" (accusative, after «действует»).
func minutesRu(n int) string {
	form := "минут"
	switch m := n % 100; {
	case m >= 11 && m <= 14:
	case m%10 == 1:
		form = "минуту"
	case m%10 >= 2 && m%10 <= 4:
		form = "минуты"
	}
	return fmt.Sprintf("%d %s", n, form)
}
