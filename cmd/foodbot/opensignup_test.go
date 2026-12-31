package main

import (
	"bytes"
	"strings"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

func TestRunOpenSignupUsage(t *testing.T) {
	t.Setenv("DATABASE_URL", "")
	for args, want := range map[string]int{
		"--slots 0": 2, "--slots 10001": 2, "--ttl 5h": 2, "--slots 5 --ttl 1m": 2, "--close --slots 5": 2, "extra": 2,
		"--slots 5": 1, "": 1, "-h": 0, // well-formed, but no database named
	} {
		var out, errb bytes.Buffer
		if got := runOpenSignup(strings.Fields(args), &out, &errb); got != want {
			t.Errorf("%q: exit %d, want %d (%s)", args, got, want, errb.String())
		}
	}
	t.Setenv("DATABASE_URL", "postgres://nobody@localhost:1/x")
	t.Setenv("HZ_AUTH", "local")
	var out, errb bytes.Buffer
	if got := runOpenSignup([]string{"--slots", "5"}, &out, &errb); got != 1 || !strings.Contains(errb.String(), "HZ_AUTH=oidc") {
		t.Errorf("local mode: %d %s", got, errb.String())
	}
}

func TestOpenSignupLine(t *testing.T) {
	now := time.Date(2027, 1, 1, 12, 0, 0, 0, time.UTC)
	o := postgres.OpenSignup{Slots: 100, Used: 7, ExpiresAt: now.Add(time.Hour)}
	if got := openSignupLine(o, true, now); !strings.Contains(got, "занято 7 из 100") || !strings.Contains(got, "открыт:") {
		t.Error(got)
	}
	o.Used = 100
	if got := openSignupLine(o, true, now); !strings.Contains(got, "закрыт") {
		t.Error(got)
	}
	if got := openSignupLine(postgres.OpenSignup{}, false, now); !strings.Contains(got, "не открывали") {
		t.Error(got)
	}
}
