package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"os/signal"
	"syscall"
	"text/tabwriter"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/config"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// `foodbot sessions` shows the device sessions of a server with HZ_AUTH=local straight from its database
// (docs/app/ADR-0002-selfhost-opensource.md, O3): which devices are signed in, whose, since when and when last
// seen — and with --revoke-all signs a person out on every device, the operator's way to cut off a lost phone
// without closing the person's access. Then `foodbot invite --for-user ID` lets them back in. Only DATABASE_URL
// is needed.

// runSessions runs `foodbot sessions [flags]`: 0 done, 1 failed, 2 wrong usage.
func runSessions(args []string, stdout, stderr io.Writer) int {
	fs := flag.NewFlagSet("foodbot sessions", flag.ContinueOnError)
	fs.SetOutput(stderr)
	user := fs.Int64("user", 0, "one person's user id: their sessions, the ended ones too")
	revoke := fs.Bool("revoke-all", false, "end every live session of --user (they sign in again by a new invite)")
	fs.Usage = func() {
		fmt.Fprintf(stderr, "usage: foodbot sessions [--user ID [--revoke-all]]\n\n"+
			"The device sessions of a server with HZ_AUTH=local. Needs DATABASE_URL.\n\n")
		fs.PrintDefaults()
	}
	if err := fs.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return 0
		}
		return 2
	}
	if fs.NArg() > 0 {
		fmt.Fprintf(stderr, "foodbot sessions: unexpected arguments %q\n", fs.Args())
		fs.Usage()
		return 2
	}
	if *revoke && *user == 0 {
		fmt.Fprintln(stderr, "foodbot sessions: --revoke-all needs --user ID (whose sessions to end)")
		return 2
	}

	cfg, err := config.LoadSessions()
	if err != nil {
		fmt.Fprintf(stderr, "foodbot sessions: %v\n", err)
		return 1
	}
	switch cfg.AuthMode {
	case config.AuthLocal, "":
	default:
		fmt.Fprintf(stderr, "Внимание: HZ_AUTH=%s — сеансы устройств бывают только на сервере с HZ_AUTH=local.\n", cfg.AuthMode)
	}
	if names := cfg.DeprecatedNames(); names != "" {
		fmt.Fprintf(stderr, "Внимание: старые имена переменных: %s\n", names)
	}

	ctx, cancel := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer cancel()
	ctx, cancelTimeout := context.WithTimeout(ctx, time.Minute)
	defer cancelTimeout()
	store, err := postgres.NewStore(ctx, cfg.DatabaseURL)
	if err != nil {
		fmt.Fprintf(stderr, "foodbot sessions: база данных: %v\n", err)
		return 1
	}
	defer store.Close()
	acc := accounts.New(store, nil, accounts.Policy{}, cliLogger(stderr))

	if *revoke {
		n, err := acc.RevokeSessions(ctx, *user)
		switch {
		case errors.Is(err, accounts.ErrInviteUserUnknown):
			fmt.Fprintf(stderr, "foodbot sessions: --user %d: такого пользователя нет\n", *user)
			return 1
		case err != nil:
			fmt.Fprintf(stderr, "foodbot sessions: %v\n", err)
			return 1
		}
		fmt.Fprintf(stdout, "Завершено сеансов пользователя %d: %d. Вернуться он сможет по приглашению: foodbot invite --for-user %d\n",
			*user, n, *user)
		return 0
	}

	list, err := acc.ListSessions(ctx, *user)
	if err != nil {
		fmt.Fprintf(stderr, "foodbot sessions: %v\n", err)
		return 1
	}
	if len(list) == 0 {
		if *user != 0 {
			fmt.Fprintf(stdout, "У пользователя %d нет сеансов.\n", *user)
		} else {
			fmt.Fprintln(stdout, "Открытых сеансов нет.")
		}
		return 0
	}
	writeSessions(stdout, list)
	return 0
}

// writeSessions prints the sessions as a table, times in UTC.
func writeSessions(w io.Writer, list []postgres.SessionInfo) {
	tw := tabwriter.NewWriter(w, 0, 0, 2, ' ', 0)
	fmt.Fprintln(tw, "ПОЛЬЗОВАТЕЛЬ\tИМЯ\tУСТРОЙСТВО\tПЛАТФОРМА\tВОШЁЛ\tБЫЛ\tСОСТОЯНИЕ")
	for _, s := range list {
		name := s.Name
		if s.Admin {
			name += " (админ)"
		}
		state := "открыт"
		if !s.RevokedAt.IsZero() {
			state = "завершён " + shortTime(s.RevokedAt)
		}
		fmt.Fprintf(tw, "%d\t%s\t%s\t%s\t%s\t%s\t%s\n", s.UserID, orDash(name), orDash(s.DeviceName), orDash(s.Platform),
			shortTime(s.CreatedAt), shortTime(s.LastSeenAt), state)
	}
	_ = tw.Flush()
}

func shortTime(t time.Time) string { return t.UTC().Format("2006-01-02 15:04") }

func orDash(s string) string {
	if s == "" {
		return "—"
	}
	return s
}
