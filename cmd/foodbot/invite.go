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

	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/config"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// `foodbot invite` makes a one-time invite of a server with HZ_AUTH=local straight in its database
// (docs/app/ADR-0002-selfhost-opensource.md, O3): the way to the first administrator, and the way back into
// their own diary for anyone after a sign-out or a lost phone (--for-user ID: a new device of that person,
// which opens their diary — so the app's administrators make one only for themselves). New people are
// invited from the app's «Люди» screen as well (AdminService.CreateInvite). It needs DATABASE_URL and
// PUBLIC_BASE_URL, and prints the code and its link: shown once, only the code's hash is stored.

// runInvite runs `foodbot invite [flags]`: 0 done, 1 failed, 2 wrong usage.
func runInvite(args []string, stdout, stderr io.Writer) int {
	fs := flag.NewFlagSet("foodbot invite", flag.ContinueOnError)
	fs.SetOutput(stderr)
	admin := fs.Bool("admin", false, "the person becomes an administrator (the first one: this is how)")
	name := fs.String("name", "", "how the person is called until they choose (shown in the app's list)")
	ttl := fs.Duration("ttl", accounts.InviteTTL, "how long the invite works: 1h to 720h")
	forUser := fs.Int64("for-user", 0, "an existing person's user id: the invite is a new device of theirs")
	fs.Usage = func() {
		fmt.Fprintf(stderr, "usage: foodbot invite [--admin] [--name NAME] [--ttl 168h] [--for-user ID]\n\n"+
			"A one-time invite of a server with HZ_AUTH=local. Needs DATABASE_URL and PUBLIC_BASE_URL.\n\n")
		fs.PrintDefaults()
	}
	if err := fs.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return 0
		}
		return 2
	}
	if fs.NArg() > 0 {
		fmt.Fprintf(stderr, "foodbot invite: unexpected arguments %q\n", fs.Args())
		fs.Usage()
		return 2
	}
	if *ttl < accounts.InviteMinTTL || *ttl > accounts.InviteMaxTTL {
		fmt.Fprintf(stderr, "foodbot invite: --ttl %v: приглашение действует от 1h до 720h\n", *ttl)
		return 1
	}

	cfg, err := config.LoadInvite()
	if err != nil {
		fmt.Fprintf(stderr, "foodbot invite: %v\n", err)
		return 1
	}
	switch cfg.AuthMode {
	case config.AuthLocal:
	case "":
		fmt.Fprintln(stderr, "Внимание: HZ_AUTH не задан. Код сработает только на сервере с HZ_AUTH=local.")
	default:
		fmt.Fprintf(stderr, "foodbot invite: HZ_AUTH=%s — приглашения работают только на сервере с HZ_AUTH=local "+
			"(здесь людей впускает сервис входа)\n", cfg.AuthMode)
		return 1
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
		fmt.Fprintf(stderr, "foodbot invite: база данных: %v\n", err)
		return 1
	}
	defer store.Close()

	inv, code, err := accounts.New(store, nil, accounts.Policy{}, cliLogger(stderr)).CreateInvite(ctx, accounts.InviteParams{
		DisplayName: *name, Admin: *admin, TTL: *ttl, ForUserID: *forUser,
	})
	switch {
	case errors.Is(err, accounts.ErrInviteTTL):
		fmt.Fprintf(stderr, "foodbot invite: --ttl %v: приглашение действует от 1h до 720h\n", *ttl)
		return 1
	case errors.Is(err, accounts.ErrInviteUserUnknown):
		fmt.Fprintf(stderr, "foodbot invite: --for-user %d: такого пользователя нет\n", *forUser)
		return 1
	case errors.Is(err, accounts.ErrInviteUserBlocked):
		fmt.Fprintf(stderr, "foodbot invite: --for-user %d: пользователь заблокирован — сначала откройте ему доступ\n", *forUser)
		return 1
	case err != nil:
		fmt.Fprintf(stderr, "foodbot invite: %v\n", err)
		return 1
	}

	who := "новый человек"
	switch {
	case inv.ForUserID != 0 && inv.Admin:
		who = fmt.Sprintf("новое устройство пользователя %d, с правами администратора", inv.ForUserID)
	case inv.ForUserID != 0:
		who = fmt.Sprintf("новое устройство пользователя %d", inv.ForUserID)
	case inv.Admin:
		who = "администратор"
	}
	if inv.DisplayName != "" {
		who += " «" + inv.DisplayName + "»"
	}
	fmt.Fprintf(stdout, "Приглашение (%s), действует один раз до %s.\n\n", who, ruTime(inv.ExpiresAt))
	fmt.Fprintf(stdout, "  Код:     %s\n", code)
	fmt.Fprintf(stdout, "  Ссылка:  %s\n\n", accounts.JoinURL(cfg.PublicBaseURL, code))
	fmt.Fprintln(stdout, "Откройте ссылку на телефоне с приложением «Хватит жрать» — или в приложении выберите «Свой сервер…»,")
	fmt.Fprintf(stdout, "введите адрес %s и код. Код показан один раз: на сервере хранится только его хэш.\n", cfg.PublicBaseURL)
	return 0
}

var ruMonths = [...]string{"января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября",
	"октября", "ноября", "декабря"}

// ruTime says an instant in UTC the Russian way: «2 января 2027, 13:00 UTC».
func ruTime(t time.Time) string {
	t = t.UTC()
	return fmt.Sprintf("%d %s %d, %02d:%02d UTC", t.Day(), ruMonths[t.Month()-1], t.Year(), t.Hour(), t.Minute())
}
