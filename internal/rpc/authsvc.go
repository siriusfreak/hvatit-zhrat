package rpc

import (
	"context"
	"errors"
	"slices"
	"strings"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/auth"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
)

const (
	// apiRevision is bumped on every proto change the app can use; minAppRevision is the oldest app
	// protocol this server still serves (older apps are told to update).
	//
	//	2: AuthMode, RedeemInvite, SignOut, the invites of AdminService, the server's own description in
	//	   GetServerInfo (ADR-0002).
	//	3: water containers (ADR-0005).
	//	4: FeedbackService and the reports of AdminService (ADR-0006), GetServerInfoResponse.feedback.
	apiRevision    = 4
	minAppRevision = 1

	// defaultInstanceName is what a server calls itself without INSTANCE_NAME.
	defaultInstanceName = "Хватит жрать"
)

// Russian messages of AuthService.RedeemInvite.
var (
	msgInviteNotHere  = i18n.T("На этом сервере входят через учётную запись, приглашения здесь не нужны", "This server signs people in with an account — invites aren't needed here")
	msgInviteEmpty    = i18n.T("Введите код приглашения — он выглядит так: K7QM-3XPV-9DNA", "Enter the invite code — it looks like this: K7QM-3XPV-9DNA")
	msgInviteInvalid  = i18n.T("Приглашение не подошло: код неверный, уже использован, отозван или устарел. Попросите у администратора новое.", "The invite didn't work: the code is wrong, already used, revoked or expired. Ask your admin for a new one.")
	msgInviteTooOften = i18n.T("Слишком много неверных кодов. Подождите 15 минут и попробуйте снова.", "Too many wrong codes. Wait 15 minutes and try again.")
)

// authServer implements hzv1.AuthServiceServer: what the app needs before it can sign in. No token.
type authServer struct {
	hzv1.UnimplementedAuthServiceServer
	d   *Deps
	acc *accounts.Service // used only without the gate (handlers called directly); see accounts()
}

func NewAuthServer(d *Deps) hzv1.AuthServiceServer {
	acc := accounts.New(d.Store, d.Objects, accounts.Policy{AdminTGIDs: d.AdminTGIDs, AIProvider: d.System.AIProvider}, d.Log)
	if d.Now != nil {
		acc.SetClock(d.Now)
	}
	return &authServer{d: d, acc: acc}
}

// accounts is the gate's accounts service (the limit of wrong invite codes is the server's, not a handler's).
func (s *authServer) accounts(ctx context.Context) *accounts.Service {
	if a := accountsFrom(ctx); a != nil {
		return a
	}
	return s.acc
}

func authModeToProto(m AuthMode) hzv1.AuthMode {
	switch m {
	case AuthModeOIDC:
		return hzv1.AuthMode_AUTH_MODE_OIDC
	case AuthModeLocal:
		return hzv1.AuthMode_AUTH_MODE_LOCAL
	case AuthModeOff:
		return hzv1.AuthMode_AUTH_MODE_OFF
	}
	return hzv1.AuthMode_AUTH_MODE_UNSPECIFIED
}

func (s *authServer) GetAuthConfig(context.Context, *hzv1.GetAuthConfigRequest) (*hzv1.GetAuthConfigResponse, error) {
	a := s.d.Auth
	switch mode := a.mode(); mode {
	case AuthModeOff:
		return &hzv1.GetAuthConfigResponse{Enabled: false, Mode: authModeToProto(mode)}, nil
	case AuthModeLocal:
		// A login of its own: no provider to name, the app asks for an invite code.
		return &hzv1.GetAuthConfigResponse{Enabled: true, Mode: authModeToProto(mode)}, nil
	}
	scopes := a.Scopes
	if len(scopes) == 0 {
		scopes = auth.DefaultScopes
	}
	return &hzv1.GetAuthConfigResponse{
		Enabled:  true,
		Issuer:   a.Issuer,
		ClientId: a.ClientID,
		Scopes:   slices.Clone(scopes),
		Mode:     hzv1.AuthMode_AUTH_MODE_OIDC,
	}, nil
}

func (s *authServer) GetServerInfo(ctx context.Context, req *hzv1.GetServerInfoRequest) (*hzv1.GetServerInfoResponse, error) {
	if v := strings.TrimSpace(req.GetAppVersion()); v != "" && s.d.Log != nil {
		s.d.Log.DebugContext(ctx, "rpc: app version", "app_version", v)
	}
	version := s.d.Version
	if version == "" {
		version = "dev"
	}
	name := s.d.Site.InstanceName
	if name == "" {
		name = defaultInstanceName
	}
	base := strings.TrimRight(s.d.PublicBaseURL, "/")
	return &hzv1.GetServerInfoResponse{
		ServerVersion:  version,
		ApiRevision:    apiRevision,
		MinAppRevision: minAppRevision,
		PrivacyUrl:     base + "/privacy",
		SupportUrl:     base + "/support",
		// Only a server with a bot names it: the import key comes from the bot (ADR-0002, O8).
		TelegramBot:  s.d.TelegramBot,
		InstanceName: name,
		AiProvider:   s.d.System.AIProvider,
		AuthMode:     authModeToProto(s.d.Auth.mode()),
		OperatorName: s.d.Site.OperatorName,
		Contact:      s.d.Site.Contact,
		Voice:        s.d.System.VoiceEnabled,
		WebSearch:    s.d.System.WebSearch,
		// Water containers (ADR-0005): WaterService's container calls, Draft.water, set_water.
		WaterContainers: true,
		// Reports from the app (ADR-0006): FeedbackService, AdminService's ListFeedback and the rest.
		Feedback: true,
	}, nil
}

// RedeemInvite trades a one-time invite for a device session (HZ_AUTH=local). No token: the invite is the
// credential. Wrong codes are limited per client address and for the whole server before any code is
// looked at (accounts.RedeemInvite).
func (s *authServer) RedeemInvite(ctx context.Context, req *hzv1.RedeemInviteRequest) (*hzv1.RedeemInviteResponse, error) {
	if s.d.Auth.mode() != AuthModeLocal {
		return nil, status.Error(codes.FailedPrecondition, say(ctx, msgInviteNotHere))
	}
	if strings.TrimSpace(req.GetCode()) == "" {
		return nil, status.Error(codes.InvalidArgument, say(ctx, msgInviteEmpty))
	}
	res, err := s.accounts(ctx).RedeemInvite(ctx, accounts.RedeemRequest{
		Code:           req.GetCode(),
		DisplayName:    req.GetDisplayName(),
		InstallationID: req.GetInstallationId(),
		DeviceName:     req.GetDeviceName(),
		Platform:       platformName(req.GetPlatform()),
		ClientIP:       clientIP(ctx, s.d.TrustedProxies),
	})
	switch {
	case errors.Is(err, accounts.ErrInviteLimit):
		return nil, StatusReason(ctx, codes.ResourceExhausted, hzv1.Reason_REASON_LIMIT, say(ctx, msgInviteTooOften))
	case errors.Is(err, accounts.ErrInviteInvalid):
		return nil, status.Error(codes.NotFound, say(ctx, msgInviteInvalid))
	case errors.Is(err, accounts.ErrInviteUserBlocked):
		return nil, StatusReason(ctx, codes.PermissionDenied, hzv1.Reason_REASON_BLOCKED, say(ctx, msgBlocked))
	case err != nil:
		return nil, s.d.Internal(ctx, "redeem invite", err)
	}
	if cl, ok := ctx.Value(callLogKey{}).(*callLog); ok {
		cl.userID.Store(res.Account.UserID)
	}
	row, err := s.d.Store.MeView(ctx, res.Account.UserID)
	if err != nil {
		// The session exists: the app signs in with it and reads itself with GetMe.
		if s.d.Log != nil {
			s.d.Log.WarnContext(ctx, "rpc: redeemed, but the account could not be read back", "user", res.Account.UserID, "err", err)
		}
		return &hzv1.RedeemInviteResponse{SessionToken: res.Token}, nil
	}
	return &hzv1.RedeemInviteResponse{SessionToken: res.Token, Me: meToProto(row, res.Account.IsAdmin, s.d.System.AIProvider)}, nil
}

// platformName is the stored name of a platform ("" when unspecified).
func platformName(p hzv1.Platform) string {
	switch p {
	case hzv1.Platform_PLATFORM_IOS:
		return "ios"
	case hzv1.Platform_PLATFORM_ANDROID:
		return "android"
	case hzv1.Platform_PLATFORM_DESKTOP:
		return "desktop"
	}
	return ""
}
