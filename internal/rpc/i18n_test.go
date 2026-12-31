package rpc

import (
	"context"
	"testing"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
)

// The language of a call: its hz-locale, else Russian; the gate's messages follow it.
func TestCallLanguage(t *testing.T) {
	plain := context.Background()
	if got := say(plain, msgSignIn); got != msgSignIn.RU {
		t.Errorf("no language: %q", got)
	}
	en := metadata.NewIncomingContext(plain, metadata.Pairs("hz-locale", "en-US"))
	if got := say(en, msgSignIn); got != msgSignIn.EN {
		t.Errorf("hz-locale en: %q", got)
	}
	if l := i18n.From(withCallLang(en)); l != i18n.EN {
		t.Errorf("withCallLang = %q", l)
	}
	bad := metadata.NewIncomingContext(plain, metadata.Pairs("hz-locale", "??"))
	if i18n.Has(withCallLang(bad)) {
		t.Error("an unreadable hz-locale names no language")
	}
	cl := &callLog{}
	cl.lang.Store(i18n.EN)
	if md := langTrailer(plain, cl); md.Get("hz-lang")[0] != "en" {
		t.Errorf("the gate's language goes into hz-lang: %v", md)
	}
	if md := langTrailer(i18n.WithLang(plain, i18n.RU), cl); md.Get("hz-lang")[0] != "ru" {
		t.Errorf("the call's own language wins: %v", md)
	}
	if got := needsConfirmMessage(i18n.EN, accounts.LinkPreview{}); got == "" || got == needsConfirmMessage(i18n.RU, accounts.LinkPreview{}) {
		t.Errorf("NEEDS_CONFIRM in English: %q", got)
	}
	if got := activityMessage(i18n.WithLang(plain, i18n.EN), 120, 0, 0); got[:6] != "Logged" {
		t.Errorf("activity message in English: %q", got)
	}
}

// Over the wire: an English call gets the gate's English message and the hz-lang trailer.
func TestGRPCAnswersInTheCallersLanguage(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	acct := hzv1.NewAccountServiceClient(ts.conn)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	expired := coreCtx(t, ts.realm.token(t, coreSub("expired-en"), -time.Minute))
	var md metadata.MD
	_, err := acct.GetMe(metadata.AppendToOutgoingContext(expired, "hz-locale", "en"), &hzv1.GetMeRequest{}, grpc.Trailer(&md))
	if status.Code(err) != codes.Unauthenticated || status.Convert(err).Message() != msgTokenExpired.EN {
		t.Fatalf("expired token in English: %v", err)
	}
	if got := md.Get("hz-lang"); len(got) != 1 || got[0] != "en" {
		t.Fatalf("hz-lang trailer: %v", md)
	}
	_, err = acct.GetMe(expired, &hzv1.GetMeRequest{}, grpc.Trailer(&md))
	if status.Convert(err).Message() != msgTokenExpired.RU {
		t.Fatalf("without hz-locale, Russian: %v", err)
	}
	_ = ctx
}
