package rpc

import (
	"context"
	"errors"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

const (
	maxAnnouncementRunes = 4000
	// announceTimeout bounds a Telegram broadcast (50 ms between messages). It does not end with the call:
	// a half-sent announcement because the admin's phone went to sleep is worse than a late answer.
	announceTimeout = 10 * time.Minute
)

// accessNotifier is an optional extension of TelegramHooks (internal/bot implements it): it tells a
// Telegram user that an administrator opened or closed their access from the app, as the bot's buttons do.
type accessNotifier interface {
	NotifyAccessChanged(ctx context.Context, userID int64, access domain.Access) error
}

// adminServer implements hzv1.AdminServiceServer. Only for Caller.IsAdmin (a linked TELEGRAM_ADMIN_USERS
// id, the admin role of the identity provider, or an administrator by invite).
type adminServer struct {
	hzv1.UnimplementedAdminServiceServer
	d   *Deps
	acc *accounts.Service // used only without the gate (handlers called directly); see accounts()
}

func NewAdminServer(d *Deps) hzv1.AdminServiceServer {
	acc := accounts.New(d.Store, d.Objects, accounts.Policy{AdminTGIDs: d.AdminTGIDs, AIProvider: d.System.AIProvider}, d.Log)
	if d.Now != nil {
		acc.SetClock(d.Now)
	}
	return &adminServer{d: d, acc: acc}
}

func (s *adminServer) accounts(ctx context.Context) *accounts.Service {
	if a := accountsFrom(ctx); a != nil {
		return a
	}
	return s.acc
}

func (s *adminServer) admin(ctx context.Context) (Caller, error) {
	c, err := MustCaller(ctx)
	if err != nil {
		return Caller{}, err
	}
	if !c.IsAdmin {
		return Caller{}, status.Error(codes.PermissionDenied, i18n.Tr(ctx, "Только для администратора.", "Admins only."))
	}
	return c, nil
}

func (s *adminServer) ListUsers(ctx context.Context, req *hzv1.ListUsersRequest) (*hzv1.ListUsersResponse, error) {
	if _, err := s.admin(ctx); err != nil {
		return nil, err
	}
	limit := int(req.GetLimit())
	if limit <= 0 {
		limit = 100
	}
	limit = min(limit, 500)
	rows, err := s.d.Store.UsersWithUsage(ctx, limit)
	if err != nil {
		return nil, s.d.Internal(ctx, "list users", err)
	}
	out := make([]*hzv1.UserUsage, 0, len(rows))
	for _, r := range rows {
		out = append(out, userUsageToProto(r))
	}
	return &hzv1.ListUsersResponse{Users: out}, nil
}

func userUsageToProto(r postgres.UserUsageRow) *hzv1.UserUsage {
	name := r.AccountName
	if name == "" {
		name = r.FirstName
	}
	username := r.Username
	if username == "" {
		username = r.AccountUsername
	}
	u := &hzv1.UserUsage{
		UserId:       r.TGUserID,
		DisplayName:  name,
		Username:     username,
		Access:       AccessToProto(domain.Access(r.Access)),
		CreatedAt:    Ts(r.CreatedAt),
		TargetsSet:   r.TargetsSet,
		Meals:        int32(r.Meals),
		MealsWeek:    int32(r.MealsWeek),
		Receipts:     int32(r.Receipts),
		WaterEntries: int32(r.Waters),
		Days:         int32(r.Days),
		AppAccount:   r.AppAccount,
		Telegram:     r.TGUserID > 0,
		OpenDrafts:   int32(r.OpenDrafts),
	}
	if r.LastMeal != nil {
		u.LastMealAt = Ts(*r.LastMeal)
	}
	return u
}

func (s *adminServer) SetAccess(ctx context.Context, req *hzv1.SetAccessRequest) (*hzv1.SetAccessResponse, error) {
	c, err := s.admin(ctx)
	if err != nil {
		return nil, err
	}
	access, ok := AccessFromProto(req.GetAccess())
	if !ok {
		return nil, status.Error(codes.InvalidArgument, i18n.Tr(ctx, "Укажите доступ: одобрен, ожидает или закрыт", "Choose the access: approved, pending or blocked"))
	}
	target := req.GetUserId()
	if target == 0 {
		return nil, status.Error(codes.InvalidArgument, i18n.Tr(ctx, "Не указан пользователь", "No user given"))
	}
	if target == c.UserID {
		return nil, status.Error(codes.FailedPrecondition, i18n.Tr(ctx, "Свой доступ менять нельзя", "You can't change your own access"))
	}
	// A Telegram administrator of the configuration is approved again on their next call (as in the bot), so
	// closing their access would change nothing but end their device sessions: it is refused as what it is.
	if access != domain.AccessApproved && slices.Contains(s.d.AdminTGIDs, target) {
		return nil, status.Error(codes.FailedPrecondition, say(ctx, msgSeedAdmin))
	}
	before, err := s.d.Store.UserUsage(ctx, target)
	if errors.Is(err, postgres.ErrUserNotFound) {
		return nil, status.Error(codes.NotFound, i18n.Tr(ctx, "Пользователь не найден", "User not found"))
	}
	if err != nil {
		return nil, s.d.Internal(ctx, "set access: read", err)
	}
	if err := s.d.Store.SetAccess(ctx, target, access); err != nil {
		if errors.Is(err, postgres.ErrUserNotFound) {
			return nil, status.Error(codes.NotFound, i18n.Tr(ctx, "Пользователь не найден", "User not found"))
		}
		return nil, s.d.Internal(ctx, "set access", err)
	}
	if s.d.Log != nil {
		s.d.Log.InfoContext(ctx, "rpc: access changed", "by", c.UserID, "user", target, "from", before.Access, "to", string(access))
	}
	// A Telegram user hears about it in Telegram, as with the bot's buttons; an app-only user (negative id)
	// has no chat: the app shows the new access on its next call.
	if target > 0 && domain.Access(before.Access) != access {
		if n, ok := s.d.Telegram.(accessNotifier); ok && n != nil {
			go func() {
				nctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 30*time.Second)
				defer cancel()
				if err := n.NotifyAccessChanged(nctx, target, access); err != nil && s.d.Log != nil {
					s.d.Log.Warn("rpc: notify access change in Telegram", "user", target, "err", err)
				}
			}()
		}
	}
	after, err := s.d.Store.UserUsage(ctx, target)
	if err != nil {
		return nil, s.d.Internal(ctx, "set access: read back", err)
	}
	return &hzv1.SetAccessResponse{User: userUsageToProto(after)}, nil
}

func (s *adminServer) PublishAnnouncement(ctx context.Context, req *hzv1.PublishAnnouncementRequest) (*hzv1.PublishAnnouncementResponse, error) {
	c, err := s.admin(ctx)
	if err != nil {
		return nil, err
	}
	text := strings.TrimSpace(strings.ReplaceAll(req.GetText(), "\r\n", "\n"))
	if text == "" {
		return nil, status.Error(codes.InvalidArgument, i18n.Tr(ctx, "Текст объявления пустой", "The announcement is empty"))
	}
	if n := utf8.RuneCountInString(text); n > maxAnnouncementRunes {
		return nil, status.Error(codes.InvalidArgument, i18n.Trf(ctx, "Слишком длинное объявление: %d символов, можно до %d", "The announcement is too long: %d characters, up to %d allowed", n, maxAnnouncementRunes))
	}
	if req.GetTelegram() && s.d.Telegram == nil {
		// Checked before storing: a retry after this error must not publish twice.
		return nil, status.Error(codes.FailedPrecondition, i18n.Tr(ctx, "Telegram на сервере не настроен — отправьте объявление только в приложение", "Telegram isn't set up on the server — send the announcement to the app only"))
	}
	a, err := s.d.Store.InsertAnnouncement(ctx, text, c.UserID)
	if err != nil {
		return nil, s.d.Internal(ctx, "publish announcement", err)
	}
	resp := &hzv1.PublishAnnouncementResponse{Announcement: announcementToProto(a)}
	if req.GetTelegram() {
		actx, cancel := context.WithTimeout(context.WithoutCancel(ctx), announceTimeout)
		defer cancel()
		sent, failed, err := s.d.Telegram.Announce(actx, text)
		if err != nil && s.d.Log != nil {
			s.d.Log.ErrorContext(ctx, "rpc: announcement to Telegram", "announcement", a.ID, "sent", sent, "failed", failed, "err", err)
		}
		resp.TelegramSent, resp.TelegramFailed = int32(sent), int32(failed)
	}
	if s.d.Log != nil {
		s.d.Log.InfoContext(ctx, "rpc: announcement published", "by", c.UserID, "announcement", a.ID,
			"telegram", req.GetTelegram(), "sent", resp.TelegramSent, "failed", resp.TelegramFailed)
	}
	return resp, nil
}

func (s *adminServer) GetSystemStatus(ctx context.Context, _ *hzv1.GetSystemStatusRequest) (*hzv1.GetSystemStatusResponse, error) {
	if _, err := s.admin(ctx); err != nil {
		return nil, err
	}
	queued, processing, err := s.d.Store.DraftQueue(ctx)
	if err != nil {
		return nil, s.d.Internal(ctx, "draft queue", err)
	}
	resp := &hzv1.GetSystemStatusResponse{
		LlmProvider:      s.d.System.LLMProvider,
		ReasoningModel:   s.d.System.ReasoningModel,
		VisionModel:      s.d.System.VisionModel,
		VoiceEnabled:     s.d.System.VoiceEnabled,
		WebSearchEnabled: s.d.System.WebSearch,
		DraftsQueued:     int32(queued),
		DraftsProcessing: int32(processing),
		ServerVersion:    s.d.Version,
	}
	if s.d.Objects != nil {
		up, lastErr, _ := s.d.Objects.Status()
		resp.StorageUp = up
		if lastErr != nil {
			resp.StorageError = lastErr.Error()
		}
	} else {
		resp.StorageError = i18n.Tr(ctx, "хранилище фото не настроено", "photo storage isn't set up")
	}
	return resp, nil
}

// --- invites (HZ_AUTH=local) ---

// msgSeedAdmin: SetAccess of an administrator named by the server's configuration.
var msgSeedAdmin = i18n.T("Этого администратора назначает конфигурация сервера (TELEGRAM_ADMIN_USERS) — закрыть ему доступ здесь нельзя", "This admin is set by the server's configuration (TELEGRAM_ADMIN_USERS) — they can't be blocked here")

// Russian messages of the invites.
var (
	msgInvitesNotHere = i18n.T("Приглашения работают только при входе по приглашениям (HZ_AUTH=local): на этом сервере людей впускает сервис входа", "Invites work only when the server signs people in by invite (HZ_AUTH=local): on this server people get in through the sign-in service")
	msgInviteTTL      = i18n.T("Срок приглашения — от 1 до 720 часов (по умолчанию 168, неделя)", "An invite lasts 1 to 720 hours (168 by default, a week)")
	msgInviteNoUser   = i18n.T("Пользователь не найден", "User not found")
	msgInviteBlocked  = i18n.T("Пользователь заблокирован — сначала откройте ему доступ", "The user is blocked — unblock them first")
	msgInviteNoID     = i18n.T("Не указано приглашение", "No invite given")
	msgInviteGone     = i18n.T("Приглашение не найдено", "Invite not found")
	msgInviteSpent    = i18n.T("Приглашение уже использовано — отозвать его нельзя. Чтобы закрыть человеку доступ, заблокируйте его в списке людей: его входы на всех устройствах завершатся.", "The invite has already been used — it can't be revoked. To close someone's access, block them in the list of people: their sign-ins on every device will end.")
	// msgInviteNotYours: a device invite opens that person's diary; %d is their user id.
	msgInviteNotYours = i18n.T("Новое устройство можно добавить только себе. Другому человеку его добавляет оператор сервера: foodbot invite --for-user %d", "You can add a new device only for yourself. For someone else, the server operator adds it: foodbot invite --for-user %d")
)

// inviter is the administrator of an invite call on a server with invites.
func (s *adminServer) inviter(ctx context.Context) (Caller, error) {
	c, err := s.admin(ctx)
	if err != nil {
		return Caller{}, err
	}
	if s.d.Auth.mode() != AuthModeLocal {
		return Caller{}, status.Error(codes.FailedPrecondition, say(ctx, msgInvitesNotHere))
	}
	return c, nil
}

func inviteToProto(inv postgres.Invite) *hzv1.Invite {
	return &hzv1.Invite{
		Id:           inv.ID,
		DisplayName:  inv.DisplayName,
		Admin:        inv.Admin,
		CreatedAt:    Ts(inv.CreatedAt),
		ExpiresAt:    Ts(inv.ExpiresAt),
		UsedAt:       Ts(inv.UsedAt),
		UsedByUserId: inv.UsedByUserID,
		Revoked:      !inv.RevokedAt.IsZero(),
		ForUserId:    inv.ForUserID,
	}
}

// CreateInvite makes a one-time invite: for a new person, or for a new device of the administrator
// themselves (for_user_id = their own id: a second phone). A new device of anyone else would open that
// person's diary to the administrator, who otherwise sees counters only, so it is PERMISSION_DENIED: the
// operator makes those (`foodbot invite --for-user`). The code is in the answer once.
func (s *adminServer) CreateInvite(ctx context.Context, req *hzv1.CreateInviteRequest) (*hzv1.CreateInviteResponse, error) {
	c, err := s.inviter(ctx)
	if err != nil {
		return nil, err
	}
	hours := req.GetTtlHours()
	if hours < 0 || hours > int32(accounts.InviteMaxTTL/time.Hour) {
		return nil, status.Error(codes.InvalidArgument, say(ctx, msgInviteTTL))
	}
	inv, code, err := s.accounts(ctx).CreateInvite(ctx, accounts.InviteParams{
		DisplayName: req.GetDisplayName(),
		Admin:       req.GetAdmin(),
		TTL:         time.Duration(hours) * time.Hour,
		ForUserID:   req.GetForUserId(),
		CreatedBy:   c.UserID,
	})
	switch {
	case errors.Is(err, accounts.ErrInviteTTL):
		return nil, status.Error(codes.InvalidArgument, say(ctx, msgInviteTTL))
	case errors.Is(err, accounts.ErrInviteNotYours):
		return nil, status.Errorf(codes.PermissionDenied, say(ctx, msgInviteNotYours), req.GetForUserId())
	case errors.Is(err, accounts.ErrInviteUserUnknown):
		return nil, status.Error(codes.NotFound, say(ctx, msgInviteNoUser))
	case errors.Is(err, accounts.ErrInviteUserBlocked):
		return nil, status.Error(codes.FailedPrecondition, say(ctx, msgInviteBlocked))
	case err != nil:
		return nil, s.d.Internal(ctx, "create invite", err)
	}
	return &hzv1.CreateInviteResponse{
		Invite:  inviteToProto(inv),
		Code:    code,
		JoinUrl: accounts.JoinURL(s.d.PublicBaseURL, code),
	}, nil
}

// ListInvites lists the open invites, newest first (all of them with include_used: used, revoked, expired).
func (s *adminServer) ListInvites(ctx context.Context, req *hzv1.ListInvitesRequest) (*hzv1.ListInvitesResponse, error) {
	if _, err := s.inviter(ctx); err != nil {
		return nil, err
	}
	list, err := s.accounts(ctx).ListInvites(ctx, req.GetIncludeUsed())
	if err != nil {
		return nil, s.d.Internal(ctx, "list invites", err)
	}
	out := make([]*hzv1.Invite, 0, len(list))
	for _, inv := range list {
		out = append(out, inviteToProto(inv))
	}
	return &hzv1.ListInvitesResponse{Invites: out}, nil
}

// RevokeInvite ends an invite nobody used yet (again: OK).
func (s *adminServer) RevokeInvite(ctx context.Context, req *hzv1.RevokeInviteRequest) (*hzv1.RevokeInviteResponse, error) {
	if _, err := s.inviter(ctx); err != nil {
		return nil, err
	}
	if req.GetInviteId() <= 0 {
		return nil, status.Error(codes.InvalidArgument, say(ctx, msgInviteNoID))
	}
	err := s.accounts(ctx).RevokeInvite(ctx, req.GetInviteId())
	switch {
	case errors.Is(err, accounts.ErrInviteNotFound):
		return nil, status.Error(codes.NotFound, say(ctx, msgInviteGone))
	case errors.Is(err, accounts.ErrInviteUsed):
		return nil, status.Error(codes.FailedPrecondition, say(ctx, msgInviteSpent))
	case err != nil:
		return nil, s.d.Internal(ctx, "revoke invite", err)
	}
	return &hzv1.RevokeInviteResponse{}, nil
}
