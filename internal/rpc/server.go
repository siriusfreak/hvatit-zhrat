package rpc

import (
	"google.golang.org/grpc"
	"google.golang.org/grpc/health"
	healthgrpc "google.golang.org/grpc/health/grpc_health_v1"
	"google.golang.org/grpc/reflection"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
)

// Register adds every service of the API to s as they are. Interceptors (auth, access, logging, recovery)
// are set by the caller when it builds s; NewGRPCServer registers through its admission instead, so that
// the interceptors run before a request is read (admission.go).
func Register(s *grpc.Server, d *Deps, withReflection bool) *health.Server {
	return register(s, s, d, withReflection)
}

// register adds every service through reg (s itself, or admittingRegistrar over it); reflection, which only
// has streams, goes to s.
func register(reg grpc.ServiceRegistrar, s *grpc.Server, d *Deps, withReflection bool) *health.Server {
	hzv1.RegisterAuthServiceServer(reg, NewAuthServer(d))
	hzv1.RegisterAccountServiceServer(reg, NewAccountServer(d))
	hzv1.RegisterProfileServiceServer(reg, NewProfileServer(d))
	hzv1.RegisterDiaryServiceServer(reg, NewDiaryServer(d))
	hzv1.RegisterCaptureServiceServer(reg, NewCaptureServer(d))
	hzv1.RegisterWaterServiceServer(reg, NewWaterServer(d))
	hzv1.RegisterActivityServiceServer(reg, NewActivityServer(d))
	hzv1.RegisterBankServiceServer(reg, NewBankServer(d))
	hzv1.RegisterProgressServiceServer(reg, NewProgressServer(d))
	hzv1.RegisterReceiptServiceServer(reg, NewReceiptServer(d))
	hzv1.RegisterRecipeServiceServer(reg, NewRecipeServer(d))
	hzv1.RegisterAdminServiceServer(reg, NewAdminServer(d))
	hzv1.RegisterFeedbackServiceServer(reg, NewFeedbackServer(d))
	hs := health.NewServer()
	healthgrpc.RegisterHealthServer(reg, hs)
	if withReflection {
		reflection.Register(s)
	}
	return hs
}
