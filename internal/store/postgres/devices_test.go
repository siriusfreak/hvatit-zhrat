package postgres

import (
	"errors"
	"fmt"
	"strings"
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

func TestUpsertDevice(t *testing.T) {
	s, ctx := testStore(t)
	a := appUser(t, s, ctx, domain.AccessApproved)
	b := appUser(t, s, ctx, domain.AccessApproved)
	inst := uniq("inst")

	if err := s.UpsertDevice(ctx, Device{InstallationID: inst, UserID: a.UserID, Platform: "ios", PushToken: "tok-1", AppVersion: "1.0.0 (1)", DeviceModel: "iPhone17,1"}, 10); err != nil {
		t.Fatal(err)
	}
	// The same installation again: updated in place, not duplicated.
	if err := s.UpsertDevice(ctx, Device{InstallationID: inst, UserID: a.UserID, Platform: "ios", PushToken: "tok-2", AppVersion: "1.0.1 (2)", DeviceModel: "iPhone17,1"}, 10); err != nil {
		t.Fatal(err)
	}
	ds, err := s.DevicesOf(ctx, a.UserID)
	if err != nil || len(ds) != 1 || ds[0].PushToken != "tok-2" || ds[0].AppVersion != "1.0.1 (2)" {
		t.Fatalf("devices of a: %+v %v", ds, err)
	}

	// A reinstall registers a new installation with the same push token: the old one loses it.
	inst2 := uniq("inst2")
	if err := s.UpsertDevice(ctx, Device{InstallationID: inst2, UserID: a.UserID, Platform: "ios", PushToken: "tok-2"}, 10); err != nil {
		t.Fatal(err)
	}
	ds, _ = s.DevicesOf(ctx, a.UserID)
	tokens := map[string]string{}
	for _, d := range ds {
		tokens[d.InstallationID] = d.PushToken
	}
	if tokens[inst] != "" || tokens[inst2] != "tok-2" {
		t.Fatalf("a push token lives on one installation: %v", tokens)
	}

	// Another person signs in on that phone: the phone shows its push token, so the installation moves.
	if err := s.UpsertDevice(ctx, Device{InstallationID: inst2, UserID: b.UserID, Platform: "ios", PushToken: "tok-2"}, 10); err != nil {
		t.Fatal(err)
	}
	if ds, _ := s.DevicesOf(ctx, b.UserID); len(ds) != 1 || ds[0].InstallationID != inst2 || ds[0].PushToken != "tok-2" {
		t.Fatalf("devices of b: %+v", ds)
	}
	if ds, _ := s.DevicesOf(ctx, a.UserID); len(ds) != 1 || ds[0].InstallationID != inst {
		t.Fatalf("devices of a after the move: %+v", ds)
	}
}

// Security regression (any account, pending ones included, took over another user's installation and
// push token through RegisterDevice): knowing an installation id or a push token is not enough to take
// either from its owner.
func TestUpsertDeviceTakesNothingFromOthers(t *testing.T) {
	s, ctx := testStore(t)
	victim := appUser(t, s, ctx, domain.AccessApproved)
	attacker := appUser(t, s, ctx, domain.AccessPending)
	instV, instV2 := uniq("victim"), uniq("victim2")
	if err := s.UpsertDevice(ctx, Device{InstallationID: instV, UserID: victim.UserID, Platform: "ios", PushToken: "apns-victim"}, 10); err != nil {
		t.Fatal(err)
	}
	if err := s.UpsertDevice(ctx, Device{InstallationID: instV2, UserID: victim.UserID, Platform: "ios", PushToken: "apns-victim-2"}, 10); err != nil {
		t.Fatal(err)
	}

	// The victim's installation id with the attacker's own token, and without any.
	for _, tok := range []string{"apns-attacker", ""} {
		if err := s.UpsertDevice(ctx, Device{InstallationID: instV, UserID: attacker.UserID, Platform: "ios", PushToken: tok}, 2); !errors.Is(err, ErrDeviceTaken) {
			t.Fatalf("taking an installation with token %q: %v", tok, err)
		}
	}
	// The victim's push token on the attacker's own installation.
	instA := uniq("attacker")
	if err := s.UpsertDevice(ctx, Device{InstallationID: instA, UserID: attacker.UserID, Platform: "ios", PushToken: "apns-victim-2"}, 2); err != nil {
		t.Fatal(err)
	}
	got := map[string]string{}
	vs, _ := s.DevicesOf(ctx, victim.UserID)
	for _, d := range vs {
		got[d.InstallationID] = d.PushToken
	}
	if len(got) != 2 || got[instV] != "apns-victim" || got[instV2] != "apns-victim-2" {
		t.Fatalf("the victim's installations changed: %v", got)
	}
	as, _ := s.DevicesOf(ctx, attacker.UserID)
	if len(as) != 1 || as[0].InstallationID != instA || as[0].PushToken != "" {
		t.Fatalf("the attacker's own row must not carry the victim's token: %+v", as)
	}
}

// A user keeps at most `keep` installations (the least recently seen go), and tokens have a bound: what
// an account that nobody approved can store is small.
func TestUpsertDeviceBounds(t *testing.T) {
	s, ctx := testStore(t)
	u := appUser(t, s, ctx, domain.AccessPending)
	var last string
	for i := range 5 {
		last = uniq(fmt.Sprintf("inst%d", i))
		if err := s.UpsertDevice(ctx, Device{InstallationID: last, UserID: u.UserID, Platform: "android", PushToken: fmt.Sprintf("fcm-%d", i)}, 2); err != nil {
			t.Fatal(err)
		}
	}
	ds, _ := s.DevicesOf(ctx, u.UserID)
	if len(ds) != 2 || ds[0].InstallationID != last {
		t.Fatalf("at most two installations, the newest first: %+v", ds)
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM devices WHERE tg_user_id = $1`, u.UserID); n != 2 {
		t.Fatalf("rows: %d", n)
	}
	if err := s.UpsertDevice(ctx, Device{InstallationID: uniq("big"), UserID: u.UserID, Platform: "ios", PushToken: strings.Repeat("x", MaxPushTokenLen+1)}, 2); err == nil {
		t.Fatal("an oversized push token was stored")
	}
}
