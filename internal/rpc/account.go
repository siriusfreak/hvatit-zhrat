package rpc

import (
	"context"
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"
	"unicode"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// accountServer implements hzv1.AccountServiceServer: the signed-in person.
type accountServer struct {
	hzv1.UnimplementedAccountServiceServer
	d   *Deps
	acc *accounts.Service // used only without the gate (handlers called directly); see accounts()
}

func NewAccountServer(d *Deps) hzv1.AccountServiceServer {
	acc := accounts.New(d.Store, d.Objects, accounts.Policy{AdminTGIDs: d.AdminTGIDs, AIProvider: d.System.AIProvider}, d.Log)
	if d.Now != nil {
		acc.SetClock(d.Now)
	}
	return &accountServer{d: d, acc: acc}
}

// accounts is the gate's accounts service, which remembers deleted logins for the next calls; s.acc only
// when the handler runs without NewGRPCServer's interceptors.
func (s *accountServer) accounts(ctx context.Context) *accounts.Service {
	if a := accountsFrom(ctx); a != nil {
		return a
	}
	return s.acc
}

func (s *accountServer) now() time.Time {
	if s.d.Now != nil {
		return s.d.Now()
	}
	return time.Now()
}

func (s *accountServer) GetMe(ctx context.Context, _ *hzv1.GetMeRequest) (*hzv1.GetMeResponse, error) {
	c, err := MustCaller(ctx)
	if err != nil {
		return nil, err
	}
	me, err := s.me(ctx, c.UserID, c.IsAdmin)
	if err != nil {
		return nil, err
	}
	return &hzv1.GetMeResponse{Me: me}, nil
}

// me reads the person's account fresh from the database.
func (s *accountServer) me(ctx context.Context, userID int64, isAdmin bool) (*hzv1.Me, error) {
	row, err := s.d.Store.MeView(ctx, userID)
	if errors.Is(err, postgres.ErrAccountNotFound) {
		return nil, status.Error(codes.NotFound, i18n.Tr(ctx, "Аккаунт не найден — войдите снова", "Account not found — please sign in again"))
	}
	if err != nil {
		return nil, s.d.Internal(ctx, "me", err)
	}
	return meToProto(row, isAdmin, s.d.System.AIProvider), nil
}

// meToProto is the person as the app sees them; aiProvider is the server's (a consent for another one is no
// consent: the app asks again, naming this one).
func meToProto(m postgres.MeRow, isAdmin bool, aiProvider string) *hzv1.Me {
	return &hzv1.Me{
		UserId:           m.UserID,
		Sub:              m.Sub,
		DisplayName:      m.DisplayName,
		Username:         m.Username,
		Email:            m.Email,
		Access:           AccessToProto(m.Access),
		IsAdmin:          isAdmin,
		Timezone:         m.Timezone,
		TelegramLinked:   m.UserID > 0,
		TelegramUsername: m.TelegramUsername,
		CreatedAt:        Ts(m.UserCreatedAt),
		AiConsent:        !m.ConsentAt.IsZero() && postgres.ConsentCovers(m.ConsentProvider, aiProvider),
		ProfileSet:       m.ProfileSet,
		TargetsSet:       m.TargetsSet,
		OpenDrafts:       int32(m.OpenDrafts),
		AutoConfirmHours: int32(m.AutoConfirmHours),
		Locale:           m.Locale,
	}
}

func (s *accountServer) UpdateMe(ctx context.Context, req *hzv1.UpdateMeRequest) (*hzv1.UpdateMeResponse, error) {
	c, err := MustCaller(ctx)
	if err != nil {
		return nil, err
	}
	// Everything is checked before anything is written: a bad field changes nothing.
	tz := strings.TrimSpace(req.GetTimezone())
	if tz != "" {
		ok, err := s.validTimezone(ctx, tz)
		if err != nil {
			return nil, s.d.Internal(ctx, "check timezone", err)
		}
		if !ok {
			return nil, status.Error(codes.InvalidArgument, i18n.Trf(ctx, "Неизвестный часовой пояс «%s»", "Unknown time zone “%s”", tz))
		}
	}
	name := ""
	if raw := req.GetDisplayName(); raw != "" {
		if name = accounts.CleanName(raw); name == "" {
			return nil, status.Error(codes.InvalidArgument, i18n.Tr(ctx, "Имя не может быть пустым", "The name can't be empty"))
		}
	}
	hours := req.GetAutoConfirmHours()
	if req.GetAutoConfirmSet() && (hours < 0 || hours > 72) {
		return nil, status.Error(codes.InvalidArgument, i18n.Tr(ctx, "Автоподтверждение — от 0 до 72 часов (0 — выключено)", "Auto-confirm is 0 to 72 hours (0 = off)"))
	}
	locale := ""
	if raw := strings.TrimSpace(req.GetLocale()); raw != "" {
		if raw != string(i18n.RU) && raw != string(i18n.EN) {
			return nil, status.Error(codes.InvalidArgument, i18n.Tr(ctx, "Язык — ru или en", "The language is ru or en"))
		}
		locale = raw
	}

	if tz != "" && tz != c.Timezone {
		if err := s.d.Store.SetTimezone(ctx, c.UserID, tz); err != nil {
			return nil, s.d.Internal(ctx, "set timezone", err)
		}
	}
	if locale != "" && locale != c.Locale {
		if err := s.d.Store.SetLocale(ctx, c.UserID, locale); err != nil {
			return nil, s.d.Internal(ctx, "set locale", err)
		}
	}
	if name != "" {
		if err := s.d.Store.SetAccountDisplayName(ctx, c.UserID, name); err != nil {
			return nil, s.d.Internal(ctx, "set display name", err)
		}
	}
	if req.GetAutoConfirmSet() {
		if err := s.d.Store.SetAutoConfirmHours(ctx, c.UserID, int(hours)); err != nil {
			return nil, s.d.Internal(ctx, "set auto confirm", err)
		}
	}
	me, err := s.me(ctx, c.UserID, c.IsAdmin)
	if err != nil {
		return nil, err
	}
	return &hzv1.UpdateMeResponse{Me: me}, nil
}

// validTimezone accepts an IANA name both Go and Postgres know: day boundaries are computed in SQL.
func (s *accountServer) validTimezone(ctx context.Context, tz string) (bool, error) {
	if tz == "Local" || len(tz) > 64 {
		return false, nil
	}
	if _, err := time.LoadLocation(tz); err != nil {
		return false, nil
	}
	return s.d.Store.TimezoneKnown(ctx, tz)
}

func (s *accountServer) LinkTelegram(ctx context.Context, req *hzv1.LinkTelegramRequest) (*hzv1.LinkTelegramResponse, error) {
	c, err := MustCaller(ctx)
	if err != nil {
		return nil, err
	}
	if strings.TrimSpace(req.GetCode()) == "" {
		return nil, StatusReason(ctx, codes.InvalidArgument, hzv1.Reason_REASON_LINK_CODE_INVALID,
			i18n.Tr(ctx, "Введите ключ из бота: команда /app", "Enter the key from the bot: the /app command"))
	}
	res, err := s.accounts(ctx).LinkTelegram(ctx, accountOfCaller(c), req.GetCode(), req.GetConfirm())
	var confirm *accounts.NeedsConfirmError
	switch {
	case errors.As(err, &confirm):
		return nil, statusWithDetail(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_NEEDS_CONFIRM,
			needsConfirmMessage(i18n.From(ctx), confirm.Preview), previewToProto(confirm.Preview))
	case errors.Is(err, accounts.ErrLinkLimit):
		return nil, StatusReason(ctx, codes.ResourceExhausted, hzv1.Reason_REASON_LIMIT,
			i18n.Tr(ctx, "Слишком много неверных ключей. Подождите 10 минут и попробуйте снова.", "Too many wrong keys. Wait 10 minutes and try again."))
	case errors.Is(err, accounts.ErrLinkCodeInvalid):
		return nil, StatusReason(ctx, codes.NotFound, hzv1.Reason_REASON_LINK_CODE_INVALID,
			i18n.Tr(ctx, "Ключ не подошёл: он неверный, уже использован или устарел. Получите новый командой /app в боте.", "The key didn't work: it's wrong, already used or expired. Get a new one with the bot's /app command."))
	case errors.Is(err, accounts.ErrAlreadyLinked):
		return nil, StatusReason(ctx, codes.AlreadyExists, hzv1.Reason_REASON_ALREADY_LINKED,
			i18n.Tr(ctx, "Этот аккаунт или этот Telegram уже привязан к другому входу.", "This account or this Telegram account is already linked to another sign-in."))
	case errors.Is(err, accounts.ErrTelegramBlocked):
		return nil, StatusReason(ctx, codes.PermissionDenied, hzv1.Reason_REASON_BLOCKED,
			i18n.Tr(ctx, "Этот Telegram-аккаунт заблокирован администратором — перенести его дневник нельзя.", "This Telegram account was blocked by an admin — its diary can't be moved."))
	case errors.Is(err, accounts.ErrAccountBlocked):
		return nil, StatusReason(ctx, codes.PermissionDenied, hzv1.Reason_REASON_BLOCKED, say(ctx, msgBlocked))
	case err != nil:
		return nil, s.d.Internal(ctx, "link telegram", err)
	}
	if res.Merged {
		s.notifyLinked(ctx, res.UserID, c)
	}
	isAdmin := c.IsAdmin || slices.Contains(s.d.AdminTGIDs, res.UserID)
	me, err := s.me(ctx, res.UserID, isAdmin)
	if err != nil {
		return nil, err
	}
	return &hzv1.LinkTelegramResponse{Linked: true, Preview: previewToProto(res.Preview), Me: me}, nil
}

// linkNotifier is an optional extension of TelegramHooks (internal/bot implements it): it tells a Telegram
// user that their diary was just bound to a login of the app, so a key used by someone else does not go
// unnoticed.
type linkNotifier interface {
	NotifyLinked(ctx context.Context, tgUserID int64, login string) error
}

// notifyLinked tells the Telegram user, in the background, which login their diary now belongs to.
func (s *accountServer) notifyLinked(ctx context.Context, tgUserID int64, c Caller) {
	n, ok := s.d.Telegram.(linkNotifier)
	if !ok || n == nil || tgUserID <= 0 {
		return
	}
	login := loginOf(c)
	go func() {
		nctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 30*time.Second)
		defer cancel()
		if err := n.NotifyLinked(nctx, tgUserID, login); err != nil && s.d.Log != nil {
			s.d.Log.Warn("rpc: tell the Telegram user about the link", "user", tgUserID, "err", err)
		}
	}()
}

// loginOf describes the caller's login for a person to recognise: name, e-mail and Keycloak username.
func loginOf(c Caller) string {
	var parts []string
	for _, v := range []string{c.Name, c.Email} {
		if v = strings.TrimSpace(v); v != "" && !slices.Contains(parts, v) {
			parts = append(parts, v)
		}
	}
	if u := strings.TrimSpace(c.Username); u != "" && !slices.Contains(parts, u) {
		parts = append(parts, "логин "+u)
	}
	if len(parts) == 0 {
		return "без имени"
	}
	return strings.Join(parts, ", ")
}

func accountOfCaller(c Caller) accounts.Account {
	return accounts.Account{
		UserID: c.UserID, Sub: c.Sub, DisplayName: c.Name, Username: c.Username, Email: c.Email,
		Access: c.Access, IsAdmin: c.IsAdmin, Timezone: c.Timezone, Consent: c.Consent,
	}
}

func previewToProto(p accounts.LinkPreview) *hzv1.LinkPreview {
	return &hzv1.LinkPreview{
		AppMeals:      int32(p.App.Meals),
		AppWater:      int32(p.App.Water),
		AppActivities: int32(p.App.Activities),
		AppReceipts:   int32(p.App.Receipts),
		TelegramMeals: int32(p.TelegramMeals),
		TelegramSince: Ts(p.TelegramSince),
		TelegramName:  p.TelegramName,
	}
}

// needsConfirmMessage is the text of NEEDS_CONFIRM: whose diary the key opens and everything the account
// made in the app that would move there (the preview's fields carry only some of it).
func needsConfirmMessage(l i18n.Lang, p accounts.LinkPreview) string {
	var parts []string
	add := func(n int, one, few, many, enOne, enOther string) {
		if n > 0 {
			parts = append(parts, fmt.Sprintf("%d %s", n, l.Plural(n, one, few, many, enOne, enOther)))
		}
	}
	add(p.App.Meals, "приём пищи", "приёма пищи", "приёмов пищи", "meal", "meals")
	add(p.App.Water, "запись воды", "записи воды", "записей воды", "water entry", "water entries")
	add(p.App.Activities, "тренировка", "тренировки", "тренировок", "workout", "workouts")
	add(p.App.Receipts, "чек", "чека", "чеков", "receipt", "receipts")
	add(p.App.Weights, "взвешивание", "взвешивания", "взвешиваний", "weigh-in", "weigh-ins")
	add(p.App.Photos, "фото", "фото", "фото", "photo", "photos")
	add(p.App.Drafts, "черновик", "черновика", "черновиков", "draft", "drafts")
	add(p.App.StepDays, "день шагов", "дня шагов", "дней шагов", "day of steps", "days of steps")
	diary := l.Pick("дневник Telegram", "a Telegram diary")
	if name := strings.TrimSpace(p.TelegramName); name != "" {
		diary = l.Pick("дневник Telegram «"+name+"»", "the Telegram diary of “"+name+"”")
	}
	if len(parts) == 0 {
		return fmt.Sprintf(l.Pick("Ключ открывает %s: после привязки этот вход будет вести его. Подтвердите привязку.",
			"The key opens %s: once linked, this sign-in will keep it. Confirm the link."), diary)
	}
	return fmt.Sprintf(l.Pick("Ключ открывает %s. В приложении уже есть %s — они переедут туда. Подтвердите перенос.",
		"The key opens %s. The app already has %s — they'll move there. Confirm the move."),
		diary, strings.Join(parts, ", "))
}

// accountPlural picks the Russian form for n: 1 приём, 2 приёма, 5 приёмов.
func accountPlural(n int, one, few, many string) string {
	n %= 100
	if n >= 11 && n <= 14 {
		return many
	}
	switch n % 10 {
	case 1:
		return one
	case 2, 3, 4:
		return few
	}
	return many
}

// statusWithDetail is StatusReason with a message attached as a status detail (the preview of a link).
func statusWithDetail(ctx context.Context, code codes.Code, reason hzv1.Reason, msg string, detail *hzv1.LinkPreview) error {
	_ = StatusReason(ctx, code, reason, msg) // sets the hz-reason trailer
	st := status.New(code, msg)
	if withDetail, err := st.WithDetails(detail); err == nil {
		st = withDetail
	}
	return st.Err()
}

func (s *accountServer) SetConsent(ctx context.Context, req *hzv1.SetConsentRequest) (*hzv1.SetConsentResponse, error) {
	c, err := MustCaller(ctx)
	if err != nil {
		return nil, err
	}
	// The consent is for the provider the consent screen named (GetServerInfo.ai_provider): a server that
	// starts with another one asks again (postgres.ReconcileAIConsent).
	if err := s.d.Store.SetConsent(ctx, c.UserID, req.GetAiPhotos(), s.now(), s.d.System.AIProvider); err != nil {
		return nil, s.d.Internal(ctx, "set consent", err)
	}
	if s.d.Log != nil {
		s.d.Log.InfoContext(ctx, "rpc: AI consent", "user", c.UserID, "consent", req.GetAiPhotos())
	}
	me, err := s.me(ctx, c.UserID, c.IsAdmin)
	if err != nil {
		return nil, err
	}
	return &hzv1.SetConsentResponse{Me: me}, nil
}

// Installations a user keeps (RegisterDevice): an approved account has a few phones and tablets; one that
// waits for approval (any Google login can make one) gets only what it needs for an "approved" push later.
const (
	maxDevicesApproved = 10
	maxDevicesPending  = 2
)

func (s *accountServer) RegisterDevice(ctx context.Context, req *hzv1.RegisterDeviceRequest) (*hzv1.RegisterDeviceResponse, error) {
	c, err := MustCaller(ctx)
	if err != nil {
		return nil, err
	}
	// Open to pending accounts (a push "access granted" later), never to blocked ones.
	if c.Access == domain.AccessBlocked {
		return nil, StatusReason(ctx, codes.PermissionDenied, hzv1.Reason_REASON_BLOCKED, say(ctx, msgBlocked))
	}
	var platform string
	switch req.GetPlatform() {
	case hzv1.Platform_PLATFORM_IOS:
		platform = "ios"
	case hzv1.Platform_PLATFORM_ANDROID:
		platform = "android"
	case hzv1.Platform_PLATFORM_DESKTOP:
		platform = "desktop"
	default:
		return nil, status.Error(codes.InvalidArgument, i18n.Tr(ctx, "Не указана платформа устройства", "No device platform given"))
	}
	inst := strings.TrimSpace(req.GetInstallationId())
	if inst == "" || len(inst) > 128 || strings.IndexFunc(inst, unicode.IsControl) >= 0 {
		return nil, status.Error(codes.InvalidArgument, i18n.Tr(ctx, "Неверный идентификатор установки", "Invalid installation ID"))
	}
	token := strings.TrimSpace(req.GetPushToken())
	if len(token) > postgres.MaxPushTokenLen || strings.IndexFunc(token, unicode.IsControl) >= 0 {
		return nil, status.Error(codes.InvalidArgument, i18n.Tr(ctx, "Неверный токен уведомлений", "Invalid notification token"))
	}
	keep := maxDevicesPending
	if c.Access == domain.AccessApproved {
		keep = maxDevicesApproved
	}
	err = s.d.Store.UpsertDevice(ctx, postgres.Device{
		InstallationID: inst,
		UserID:         c.UserID,
		Platform:       platform,
		PushToken:      token,
		AppVersion:     clipBytes(req.GetAppVersion(), 64),
		DeviceModel:    clipBytes(req.GetDeviceModel(), 128),
	}, keep)
	switch {
	case errors.Is(err, postgres.ErrDeviceTaken):
		// Another account's installation: it stays theirs. The answer is the same as for a success, so the
		// call cannot be used to learn which installation ids exist.
		if s.d.Log != nil {
			s.d.Log.InfoContext(ctx, "rpc: device of another account not moved", "user", c.UserID)
		}
	case err != nil:
		return nil, s.d.Internal(ctx, "register device", err)
	}
	return &hzv1.RegisterDeviceResponse{}, nil
}

// clipBytes trims s and cuts it to at most n bytes on a character boundary.
func clipBytes(s string, n int) string {
	s = strings.TrimSpace(s)
	if len(s) <= n {
		return s
	}
	cut := 0
	for i := range s {
		if i > n {
			break
		}
		cut = i
	}
	return s[:cut]
}

// msgDeleteMoved: a deletion that met a Telegram link committed a moment earlier.
var msgDeleteMoved = i18n.T("Аккаунт только что привязан к дневнику Telegram — удаление сотрёт и его. Ничего не удалено: откройте приложение заново и подтвердите удаление ещё раз.", "The account was just linked to a Telegram diary — deleting would erase that too. Nothing was deleted: reopen the app and confirm the deletion again.")

// DeleteAccount deletes the diary, the photos and the login; with HZ_AUTH=local also every device session
// and the person's invites (postgres.DeleteAccountData), so the token of this very call stops working.
func (s *accountServer) DeleteAccount(ctx context.Context, req *hzv1.DeleteAccountRequest) (*hzv1.DeleteAccountResponse, error) {
	c, err := MustCaller(ctx)
	if err != nil {
		return nil, err
	}
	if !req.GetConfirm() {
		return nil, status.Error(codes.InvalidArgument, i18n.Tr(ctx, "Подтвердите удаление аккаунта", "Confirm the account deletion"))
	}
	acc := s.accounts(ctx)
	keys, err := acc.DeleteAccount(ctx, c.UserID, c.Sub)
	switch {
	case errors.Is(err, postgres.ErrUserNotFound):
		return &hzv1.DeleteAccountResponse{}, nil // gone already: a repeat after a lost answer
	case errors.Is(err, postgres.ErrAccountMoved):
		// A Telegram link committed while this call waited: the login now opens the Telegram diary, which a
		// deletion would wipe too. Nothing was deleted; the app asks again with that warning.
		return nil, StatusReason(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_NEEDS_CONFIRM, say(ctx, msgDeleteMoved))
	case err != nil:
		return nil, s.d.Internal(ctx, "delete account", err)
	}
	// The photos go after the answer: the diary is deleted, the person need not wait for storage (which is
	// retried while it is down; every key is logged).
	acc.PurgeLater(c.UserID, keys)
	return &hzv1.DeleteAccountResponse{}, nil
}

// SignOut ends the calling device's session (HZ_AUTH=local): its token stops working at once, a stream it
// holds ends within sessionRecheck, the push registration of that installation goes, and the other devices
// of the person keep theirs. With an identity provider there is nothing to end here — the app revokes its
// tokens at the provider — and the answer is OK.
func (s *accountServer) SignOut(ctx context.Context, _ *hzv1.SignOutRequest) (*hzv1.SignOutResponse, error) {
	c, err := MustCaller(ctx)
	if err != nil {
		return nil, err
	}
	if len(c.Session) == 0 {
		return &hzv1.SignOutResponse{}, nil
	}
	if err := s.accounts(ctx).SignOut(ctx, c.Session); err != nil {
		return nil, s.d.Internal(ctx, "sign out", err)
	}
	if s.d.Log != nil {
		s.d.Log.InfoContext(ctx, "rpc: signed out", "user", c.UserID)
	}
	return &hzv1.SignOutResponse{}, nil
}

func (s *accountServer) ListAnnouncements(ctx context.Context, req *hzv1.ListAnnouncementsRequest) (*hzv1.ListAnnouncementsResponse, error) {
	if _, err := MustCaller(ctx); err != nil {
		return nil, err
	}
	list, err := s.d.Store.ListAnnouncements(ctx, max(req.GetAfterId(), 0), 50)
	if err != nil {
		return nil, s.d.Internal(ctx, "list announcements", err)
	}
	out := make([]*hzv1.Announcement, 0, len(list))
	for _, a := range list {
		out = append(out, announcementToProto(a))
	}
	return &hzv1.ListAnnouncementsResponse{Announcements: out}, nil
}

func announcementToProto(a postgres.Announcement) *hzv1.Announcement {
	return &hzv1.Announcement{Id: a.ID, CreatedAt: Ts(a.CreatedAt), Text: a.Text}
}
