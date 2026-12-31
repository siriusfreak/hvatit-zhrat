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
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/config"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// `foodbot open-signup` opens the door of a server with HZ_AUTH=oidc for a number of new people: their accounts
// are approved at once, without an administrator (one link for a whole chat). It closes by itself when the places
// or the time run out; then new accounts wait for approval as before. Without flags it says how it stands.
// Anyone who signs in while it is open takes a place, whatever link they came by. Only DATABASE_URL is needed.

const (
	openSignupMaxSlots = 10000
	openSignupMinTTL   = time.Hour
	openSignupMaxTTL   = 90 * 24 * time.Hour
)

// runOpenSignup runs `foodbot open-signup [flags]`: 0 done, 1 failed, 2 wrong usage.
func runOpenSignup(args []string, stdout, stderr io.Writer) int {
	fs := flag.NewFlagSet("foodbot open-signup", flag.ContinueOnError)
	fs.SetOutput(stderr)
	slots := fs.Int("slots", 0, "let this many new people in without approval (counts from zero again)")
	ttl := fs.Duration("ttl", 30*24*time.Hour, "with --slots: for how long, 1h to 2160h")
	closeNow := fs.Bool("close", false, "close it now; the people already in stay")
	fs.Usage = func() {
		fmt.Fprintf(stderr, "usage: foodbot open-signup [--slots N [--ttl 720h] | --close]\n\n"+
			"New accounts of a server with HZ_AUTH=oidc get in without approval. Needs DATABASE_URL.\n\n")
		fs.PrintDefaults()
	}
	if err := fs.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return 0
		}
		return 2
	}
	given := map[string]bool{}
	fs.Visit(func(f *flag.Flag) { given[f.Name] = true })
	switch {
	case fs.NArg() > 0:
		fmt.Fprintf(stderr, "foodbot open-signup: unexpected arguments %q\n", fs.Args())
		return 2
	case *closeNow && (given["slots"] || given["ttl"]), given["ttl"] && !given["slots"]:
		fmt.Fprintln(stderr, "foodbot open-signup: --slots N [--ttl D], or --close alone")
		return 2
	case given["slots"] && (*slots < 1 || *slots > openSignupMaxSlots):
		fmt.Fprintf(stderr, "foodbot open-signup: --slots %d: 1 to %d\n", *slots, openSignupMaxSlots)
		return 2
	case *ttl < openSignupMinTTL || *ttl > openSignupMaxTTL:
		fmt.Fprintf(stderr, "foodbot open-signup: --ttl %v: 1h to 2160h\n", *ttl)
		return 2
	}

	cfg, err := config.LoadOpenSignup()
	if err != nil {
		fmt.Fprintf(stderr, "foodbot open-signup: %v\n", err)
		return 1
	}
	if cfg.AuthMode != config.AuthOIDC && cfg.AuthMode != "" {
		fmt.Fprintf(stderr, "foodbot open-signup: HZ_AUTH=%s — открытый вход бывает только на сервере с HZ_AUTH=oidc "+
			"(для HZ_AUTH=local есть foodbot invite)\n", cfg.AuthMode)
		return 1
	}

	ctx, cancel := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer cancel()
	ctx, cancelTimeout := context.WithTimeout(ctx, time.Minute)
	defer cancelTimeout()
	store, err := postgres.NewStore(ctx, cfg.DatabaseURL)
	if err != nil {
		fmt.Fprintf(stderr, "foodbot open-signup: база данных: %v\n", err)
		return 1
	}
	defer store.Close()

	switch {
	case *closeNow:
		err = store.CloseOpenSignup(ctx)
	case given["slots"]:
		_, err = store.SetOpenSignup(ctx, *slots, time.Now().Add(*ttl))
	}
	if err == nil {
		var o postgres.OpenSignup
		var ok bool
		if o, ok, err = store.OpenSignup(ctx); err == nil {
			fmt.Fprintln(stdout, openSignupLine(o, ok, time.Now()))
			return 0
		}
	}
	fmt.Fprintf(stderr, "foodbot open-signup: %v\n", err)
	return 1
}

func openSignupLine(o postgres.OpenSignup, ok bool, now time.Time) string {
	switch {
	case !ok:
		return "Вход без одобрения не открывали: новые аккаунты ждут администратора."
	case o.Open(now):
		return fmt.Sprintf("Вход без одобрения открыт: занято %d из %d мест, до %s.", o.Used, o.Slots, ruTime(o.ExpiresAt))
	default:
		return fmt.Sprintf("Вход без одобрения закрыт: было занято %d из %d мест. Новые аккаунты ждут администратора.", o.Used, o.Slots)
	}
}
