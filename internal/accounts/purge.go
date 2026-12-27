package accounts

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"slices"
	"time"
)

// Removing the photos of a deleted account (ADR-0001, «Удаление аккаунта»: after the transaction, best
// effort, errors to the log). The rows are gone by then, so the log is the record of the keys: all of them
// are logged when the removal starts, and every one that could not be removed is logged again when it ends —
// after retrying for purgeFor while the storage is down or refuses, or at once when the server stops. What
// the log lists that way is for the operator to remove by hand.

const (
	// purgeFor bounds how long a removal keeps retrying (a storage outage over a night is covered).
	purgeFor = 24 * time.Hour
	// purgeLogChunk is how many keys go into one log line.
	purgeLogChunk = 50
)

// defaultPurgeBackoff are the pauses between the rounds of a removal; the last one repeats.
var defaultPurgeBackoff = []time.Duration{
	5 * time.Second, 15 * time.Second, 30 * time.Second, time.Minute, 2 * time.Minute, 5 * time.Minute,
}

// PurgeLater removes the photos of a deleted account in the background (PurgePhotos), for at most purgeFor
// and no longer than the service's lifetime (SetLifetime).
func (s *Service) PurgeLater(userID int64, keys []string) {
	if len(keys) == 0 {
		return
	}
	s.life.Go(func(life context.Context) {
		ctx, cancel := context.WithTimeout(life, purgeFor)
		defer cancel()
		s.PurgePhotos(ctx, userID, keys)
	})
}

// PurgePhotos removes the objects of a deleted account and returns how many went and how many are left.
// While the storage is down, or refuses some of them, it waits and tries those again, until all are gone or
// ctx ends; whatever is left then is logged as an error, key by key.
func (s *Service) PurgePhotos(ctx context.Context, userID int64, keys []string) (deleted, failed int) {
	if len(keys) == 0 {
		return 0, 0
	}
	s.logKeys(ctx, slog.LevelInfo, "accounts: removing the photos of a deleted account", userID, keys)
	if s.objs == nil {
		s.logKeys(ctx, slog.LevelError, "accounts: no photo storage configured — remove these photos of a deleted account by hand",
			userID, keys)
		return 0, len(keys)
	}
	pending := slices.Clone(keys)
	for round := 0; ; round++ {
		// A storage known to be down is asked again first (Watch may be far off), then the keys go.
		if ctx.Err() == nil && (s.objs.Available() || s.objs.EnsureBucket(ctx) == nil) {
			n, failures := s.objs.DeleteMany(ctx, pending)
			deleted += n
			pending = slices.DeleteFunc(pending, func(k string) bool { _, bad := failures[k]; return !bad })
			if len(pending) == 0 {
				s.log.InfoContext(ctx, "accounts: photos of a deleted account removed", "user", userID, "deleted", deleted)
				return deleted, 0
			}
			s.log.WarnContext(ctx, "accounts: photos of a deleted account not removed yet, retrying",
				"user", userID, "left", len(pending), "err", firstError(failures))
		}
		select {
		case <-ctx.Done():
			why := "the server is stopping"
			if errors.Is(ctx.Err(), context.DeadlineExceeded) {
				why = "gave up retrying"
			}
			s.logKeys(context.WithoutCancel(ctx), slog.LevelError, "accounts: photos of a deleted account NOT removed — remove them by hand",
				userID, pending, "why", why)
			return deleted, len(pending)
		case <-time.After(s.purgePause(round)):
		}
	}
}

func (s *Service) purgePause(round int) time.Duration {
	if len(s.purgeBackoff) == 0 {
		return time.Second
	}
	return s.purgeBackoff[min(round, len(s.purgeBackoff)-1)]
}

// logKeys writes the keys in lines of purgeLogChunk, each with the user and the total.
func (s *Service) logKeys(ctx context.Context, level slog.Level, msg string, userID int64, keys []string, extra ...any) {
	parts := (len(keys) + purgeLogChunk - 1) / purgeLogChunk
	for i := range parts {
		chunk := keys[i*purgeLogChunk : min((i+1)*purgeLogChunk, len(keys))]
		attrs := []any{"user", userID, "photos", len(keys), "part", fmt.Sprintf("%d/%d", i+1, parts), "keys", chunk}
		s.log.Log(ctx, level, msg, append(attrs, extra...)...)
	}
}

// firstError is the error of the smallest failed key, for a log line.
func firstError(failures map[string]error) error {
	var first string
	for k := range failures {
		if first == "" || k < first {
			first = k
		}
	}
	return failures[first]
}
