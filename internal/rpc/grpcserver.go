package rpc

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/encoding"
	encproto "google.golang.org/grpc/encoding/proto"
	"google.golang.org/grpc/health"
	healthpb "google.golang.org/grpc/health/grpc_health_v1"
	"google.golang.org/grpc/keepalive"

	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/auth"
)

// ServerOptions are the settings of NewGRPCServer that are not in Deps.
type ServerOptions struct {
	ApproveRole string // OIDC_APPROVE_ROLE: a new account with it is approved at once
	AdminRole   string // OIDC_ADMIN_ROLE: administrators of the app
	DevUserID   int64  // HZ_DEV_USER_ID: the caller of every call while d.Auth.Enabled is false
	Reflection  bool   // HZ_REFLECTION=1: gRPC reflection for grpcurl
	// Shutdown is cancelled when the process starts stopping: open streams end at once with UNAVAILABLE
	// (the app reconnects to the next pod) instead of holding GracefulStop up. nil = never.
	Shutdown context.Context
	// Background holds the work that outlives a call: the photo removals of deleted accounts. The process
	// calls its End last, after the server has stopped, so a removal in flight gets the whole shutdown to
	// finish and logs what it leaves. nil: they end with Shutdown.
	Background *accounts.Lifetime

	// admission replaces defaultAdmission (tests).
	admission *admissionLimits
	// redeem replaces the limit of wrong invite codes (tests).
	redeem *redeemLimits
	// sessionRecheck replaces how often a stream of HZ_AUTH=local checks its session (tests).
	sessionRecheck time.Duration
}

// redeemLimits are accounts.Service.SetRedeemLimits' arguments.
type redeemLimits struct {
	perClient, global int
	window            time.Duration
}

// NewGRPCServer builds the API's server: interceptors (logging, recovery, auth, the access gate), limits,
// keepalive, every service of proto/hvatit/v1 (Register), health SERVING and reflection when asked.
// checker is required with AuthModeOIDC and unused otherwise (HZ_AUTH=local checks device sessions in the
// database, HZ_AUTH=off makes every call the dev user).
func NewGRPCServer(d *Deps, checker *auth.Checker, opts ServerOptions) (*grpc.Server, *health.Server, error) {
	if d == nil || d.Store == nil {
		return nil, nil, errors.New("grpc server: Deps with a store are required")
	}
	mode := d.Auth.mode()
	switch {
	case mode == AuthModeOIDC && checker == nil:
		return nil, nil, errors.New("grpc server: OIDC authentication is on but there is no token checker")
	case mode == AuthModeOff && opts.DevUserID == 0:
		return nil, nil, errors.New("grpc server: authentication is off but there is no dev user id")
	case mode != AuthModeOIDC && mode != AuthModeLocal && mode != AuthModeOff:
		return nil, nil, fmt.Errorf("grpc server: unknown auth mode %q", mode)
	}
	log := d.Log
	if log == nil {
		log = slog.Default()
	}
	acc := accounts.New(d.Store, d.Objects, accounts.Policy{
		ApproveRole: opts.ApproveRole, AdminRole: opts.AdminRole, AdminTGIDs: d.AdminTGIDs, AIProvider: d.System.AIProvider,
	}, log)
	if d.Now != nil {
		acc.SetClock(d.Now)
	}
	// Photos of deleted accounts that are still being removed when the process stops are logged then.
	life := opts.Background
	if life == nil {
		life = accounts.NewLifetime()
		if opts.Shutdown != nil {
			context.AfterFunc(opts.Shutdown, func() { life.End(0) })
		}
	}
	acc.SetLifetime(life)
	if opts.redeem != nil {
		acc.SetRedeemLimits(opts.redeem.perClient, opts.redeem.global, opts.redeem.window)
	}
	g := &gate{d: d, checker: checker, acc: acc, devUserID: opts.DevUserID, shutdown: opts.Shutdown, log: log, recheck: opts.sessionRecheck}
	limits := defaultAdmission
	if opts.admission != nil {
		limits = *opts.admission
	}
	if d.quota == nil {
		d.quota = newAIQuota(d.Now)
	}
	if d.enrichTurns == nil {
		d.enrichTurns = make(chan struct{}, 2)
	}
	adm := newAdmission(limits, mode)

	s := grpc.NewServer(
		// Admission (admission.go): the caller is known before a request is read, every request type has
		// its bound, bodies are received a few at a time and must arrive in time.
		grpc.InTapHandle(adm.tap),
		grpc.ForceServerCodecV2(capCodec{encoding.GetCodecV2(encproto.Name)}),
		grpc.ChainUnaryInterceptor(g.logUnary, g.recoverUnary, g.authUnary),
		grpc.ChainStreamInterceptor(g.logStream, g.recoverStream, g.authStream, adm.admitStream),
		grpc.MaxRecvMsgSize(MaxRecvMsgSize),
		grpc.MaxConcurrentStreams(maxConcurrentStreams),
		grpc.StaticStreamWindowSize(streamWindow),
		grpc.StaticConnWindowSize(connWindow),
		// The app pings every 45 s while a stream is open (tonic); the default floor of 5 minutes would make
		// grpc-go close its connection with ENHANCE_YOUR_CALM.
		grpc.KeepaliveEnforcementPolicy(keepalive.EnforcementPolicy{MinTime: 15 * time.Second, PermitWithoutStream: true}),
		grpc.KeepaliveParams(keepalive.ServerParameters{Time: 2 * time.Minute, Timeout: 20 * time.Second}),
	)
	hs := register(admittingRegistrar{s: s, a: adm}, s, d, opts.Reflection)
	hs.SetServingStatus("", healthpb.HealthCheckResponse_SERVING)
	for name := range s.GetServiceInfo() {
		hs.SetServingStatus(name, healthpb.HealthCheckResponse_SERVING)
	}
	return s, hs, nil
}

// StopGracefully stops the server: health NOT_SERVING first (readiness drops, Envoy stops routing), then
// GracefulStop, which lets running calls finish for at most timeout before Stop cuts them.
func StopGracefully(s *grpc.Server, hs *health.Server, timeout time.Duration) {
	if hs != nil {
		hs.Shutdown()
	}
	done := make(chan struct{})
	go func() {
		s.GracefulStop()
		close(done)
	}()
	select {
	case <-done:
	case <-time.After(timeout):
		s.Stop()
		<-done
	}
}
