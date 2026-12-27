package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
)

// KcalAdjustmentForDay returns the summed kcal delta applied to the user's
// calendar day `daysAgo` days before "today" in their timezone (0 = today,
// 1 = yesterday, -1 = tomorrow). Added to the base daily target to get the
// effective target for that day.
func (s *Store) KcalAdjustmentForDay(ctx context.Context, tgUserID int64, daysAgo int) (int, error) {
	var sum int
	err := s.pool.QueryRow(ctx, `
		SELECT COALESCE(SUM(a.delta_kcal), 0)
		FROM day_adjustments a
		JOIN users u ON u.tg_user_id = a.tg_user_id
		WHERE a.tg_user_id = $1
		  AND a.day = ((NOW() AT TIME ZONE u.timezone)::date - $2::int)
	`, tgUserID, daysAgo).Scan(&sum)
	if err != nil {
		return 0, fmt.Errorf("kcal adjustment for day: %w", err)
	}
	return sum, nil
}

// AddDayAdjustment records a kcal delta on the user's calendar day `daysAgo`
// days before today in their timezone (0 = today, -1 = tomorrow, …). The day
// is resolved server-side from the user's timezone so callers only pass the
// offset.
func (s *Store) AddDayAdjustment(ctx context.Context, tgUserID int64, daysAgo, deltaKcal int, reason string) error {
	tag, err := s.pool.Exec(ctx, `
		INSERT INTO day_adjustments (tg_user_id, day, delta_kcal, reason)
		SELECT $1, ((NOW() AT TIME ZONE u.timezone)::date - $2::int), $3, $4
		FROM users u WHERE u.tg_user_id = $1
	`, tgUserID, daysAgo, deltaKcal, reason)
	if err != nil {
		return fmt.Errorf("add day adjustment: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return ErrUserNotFound
	}
	return nil
}

// AddDayAdjustmentOn records a delta on an EXPLICIT calendar day — the day
// value handed back by UpcomingAdjustments. Repayment walks those rows, so
// addressing them by date avoids converting back to an offset and getting
// the timezone wrong at midnight.
func (s *Store) AddDayAdjustmentOn(ctx context.Context, tgUserID int64, day time.Time, deltaKcal int, reason string) error {
	_, err := s.pool.Exec(ctx, `
		INSERT INTO day_adjustments (tg_user_id, day, delta_kcal, reason)
		VALUES ($1, $2::date, $3, $4)
	`, tgUserID, day, deltaKcal, reason)
	if err != nil {
		return fmt.Errorf("add day adjustment on %s: %w", day.Format("2006-01-02"), err)
	}
	return nil
}

// RepayDebt puts a credit against the days whose target was lowered,
// nearest first, never paying a day more than it owes. Returns how much
// actually landed — less than kcal when the debt runs out first, which is
// deliberate: working out may cancel a debt but must not invent a surplus.
func (s *Store) RepayDebt(ctx context.Context, tgUserID int64, kcal, horizonDays int, reason string) (int, error) {
	if kcal <= 0 {
		return 0, nil
	}
	adj, err := s.UpcomingAdjustments(ctx, tgUserID, horizonDays)
	if err != nil {
		return 0, err
	}
	left, applied := kcal, 0
	for _, a := range adj {
		if left <= 0 {
			break
		}
		if a.DeltaKcal >= 0 {
			continue // this day owes nothing
		}
		take := -a.DeltaKcal
		if take > left {
			take = left
		}
		if err := s.AddDayAdjustmentOn(ctx, tgUserID, a.Day, take, reason); err != nil {
			return applied, err
		}
		applied += take
		left -= take
	}
	return applied, nil
}

// AdjustmentReasonExists reports whether any adjustment row with the given
// reason already exists for the user — used to avoid carrying the same source
// day's surplus over twice.
func (s *Store) AdjustmentReasonExists(ctx context.Context, tgUserID int64, reason string) (bool, error) {
	var n int
	err := s.pool.QueryRow(ctx,
		`SELECT COUNT(*) FROM day_adjustments WHERE tg_user_id = $1 AND reason = $2`,
		tgUserID, reason).Scan(&n)
	if err != nil {
		return false, fmt.Errorf("adjustment reason exists: %w", err)
	}
	return n > 0, nil
}

// DayAdjustment is one calendar day's kcal correction, summed over every
// carryover that touched it.
type DayAdjustment struct {
	Day       time.Time // the user's calendar day
	DeltaKcal int       // negative lowers that day's target, positive raises it
	Entries   int       // how many carryovers make it up
	Reasons   []string  // their reason tags ("carry:2026-09-18")
}

// UpcomingAdjustments returns the corrections standing on today and the next
// days-1 calendar days in the user's timezone — the contents of the "bank"
// the user is shown. Days with a net zero are left out; they are simply
// normal days.
func (s *Store) UpcomingAdjustments(ctx context.Context, tgUserID int64, days int) ([]DayAdjustment, error) {
	if days <= 0 {
		days = 14
	}
	rows, err := s.pool.Query(ctx, `
		SELECT a.day, SUM(a.delta_kcal)::int, COUNT(*)::int,
		       ARRAY_AGG(DISTINCT COALESCE(a.reason, '')) 
		FROM day_adjustments a
		JOIN users u ON u.tg_user_id = a.tg_user_id
		WHERE a.tg_user_id = $1
		  AND a.day >= (NOW() AT TIME ZONE u.timezone)::date
		  AND a.day <  (NOW() AT TIME ZONE u.timezone)::date + $2::int
		GROUP BY a.day
		HAVING SUM(a.delta_kcal) <> 0
		ORDER BY a.day
	`, tgUserID, days)
	if err != nil {
		return nil, fmt.Errorf("upcoming adjustments: %w", err)
	}
	defer rows.Close()
	var out []DayAdjustment
	for rows.Next() {
		var a DayAdjustment
		if err := rows.Scan(&a.Day, &a.DeltaKcal, &a.Entries, &a.Reasons); err != nil {
			return nil, err
		}
		out = append(out, a)
	}
	return out, rows.Err()
}

// SpreadBank re-lays everything standing in the bank — the net of all
// corrections from today on — evenly over `days` days starting today.
// Nothing is deleted: burn rows also tell the progress charts when activity
// happened, and carry rows guard against carrying a day twice. The reshuffle
// is written as offsetting rows tagged with reason. Returns the total spread.
func (s *Store) SpreadBank(ctx context.Context, tgUserID int64, days int, reason string) (int, error) {
	return s.spreadBank(ctx, tgUserID, nil, days, reason)
}

// SpreadBankFrom is SpreadBank with today given by the caller (a civil date in the user's zone).
func (s *Store) SpreadBankFrom(ctx context.Context, tgUserID int64, today time.Time, days int, reason string) (int, error) {
	return s.spreadBank(ctx, tgUserID, &today, days, reason)
}

func (s *Store) spreadBank(ctx context.Context, tgUserID int64, todayArg *time.Time, days int, reason string) (int, error) {
	if days < 1 {
		return 0, fmt.Errorf("spread bank over %d days", days)
	}
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return 0, fmt.Errorf("spread bank: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()

	// Locking the user row serialises two taps on the button.
	today, err := lockUserToday(ctx, tx, tgUserID, todayArg)
	if err != nil {
		return 0, fmt.Errorf("spread bank: %w", err)
	}
	rows, err := tx.Query(ctx, `SELECT day, SUM(delta_kcal)::int FROM day_adjustments
		WHERE tg_user_id = $1 AND day >= $2::date GROUP BY day`, tgUserID, today)
	if err != nil {
		return 0, fmt.Errorf("spread bank: %w", err)
	}
	have := map[string]int{}
	dates := map[string]time.Time{}
	total := 0
	for rows.Next() {
		var d time.Time
		var v int
		if err := rows.Scan(&d, &v); err != nil {
			rows.Close()
			return 0, err
		}
		k := d.Format("2006-01-02")
		have[k], dates[k] = v, d
		total += v
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return 0, err
	}

	want := map[string]int{}
	for i, share := range evenShares(total, days) {
		d := today.AddDate(0, 0, i)
		k := d.Format("2006-01-02")
		want[k], dates[k] = share, d
	}
	for k, d := range dates {
		if delta := want[k] - have[k]; delta != 0 {
			if _, err := tx.Exec(ctx, `INSERT INTO day_adjustments (tg_user_id, day, delta_kcal, reason)
				VALUES ($1, $2::date, $3, $4)`, tgUserID, d, delta, reason); err != nil {
				return 0, fmt.Errorf("spread bank on %s: %w", k, err)
			}
		}
	}
	if err := tx.Commit(ctx); err != nil {
		return 0, fmt.Errorf("spread bank: %w", err)
	}
	return total, nil
}

// evenShares splits total into n whole parts that differ by at most one,
// the bigger ones first, summing exactly to total.
func evenShares(total, n int) []int {
	out := make([]int, n)
	base, rem := total/n, total%n // rem carries total's sign
	for i := range out {
		out[i] = base
		switch {
		case rem > 0 && i < rem:
			out[i]++
		case rem < 0 && i < -rem:
			out[i]--
		}
	}
	return out
}

// CreditPendingActivity puts workouts logged since `since` that have not
// gone into a debt yet against the debt that stands now — nearest day
// first, never more than a day owes. It exists for the order people actually
// do things in: the workout is logged in the morning, yesterday's surplus is
// carried a minute later, and the walk should still pay for it. Each
// workout remembers how much of it was credited, so nothing counts twice.
// Returns the workouts that paid something, with CreditedKcal set to the
// amount credited by THIS call.
func (s *Store) CreditPendingActivity(ctx context.Context, tgUserID int64, since time.Time, horizonDays int) ([]ActivityEntry, error) {
	return s.creditPendingActivity(ctx, tgUserID, nil, since, horizonDays)
}

// CreditPendingActivityOn is CreditPendingActivity with today given by the caller (a civil date in the
// user's zone).
func (s *Store) CreditPendingActivityOn(ctx context.Context, tgUserID int64, today, since time.Time, horizonDays int) ([]ActivityEntry, error) {
	return s.creditPendingActivity(ctx, tgUserID, &today, since, horizonDays)
}

func (s *Store) creditPendingActivity(ctx context.Context, tgUserID int64, todayArg *time.Time, since time.Time, horizonDays int) ([]ActivityEntry, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return nil, fmt.Errorf("credit activity: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()

	today, err := lockUserToday(ctx, tx, tgUserID, todayArg)
	if err != nil {
		return nil, fmt.Errorf("credit activity: %w", err)
	}

	// What each day still owes, nearest first.
	rows, err := tx.Query(ctx, `SELECT day, SUM(delta_kcal)::int FROM day_adjustments
		WHERE tg_user_id = $1 AND day >= $2::date AND day < $2::date + $3::int
		GROUP BY day HAVING SUM(delta_kcal) < 0 ORDER BY day`, tgUserID, today, horizonDays)
	if err != nil {
		return nil, fmt.Errorf("credit activity: %w", err)
	}
	type owed struct {
		day  time.Time
		left int
	}
	var debts []owed
	for rows.Next() {
		var o owed
		if err := rows.Scan(&o.day, &o.left); err != nil {
			rows.Close()
			return nil, err
		}
		o.left = -o.left
		debts = append(debts, o)
	}
	rows.Close()
	if len(debts) == 0 {
		return nil, nil
	}

	rows, err = tx.Query(ctx, `SELECT `+activityCols+` FROM activity_entries
		WHERE tg_user_id = $1 AND done_at >= $2 AND kcal > credited_kcal AND `+liveActivity+`
		ORDER BY done_at`, tgUserID, since)
	if err != nil {
		return nil, fmt.Errorf("credit activity: %w", err)
	}
	var pending []ActivityEntry
	for rows.Next() {
		e, err := scanActivity(rows)
		if err != nil {
			rows.Close()
			return nil, err
		}
		pending = append(pending, e)
	}
	rows.Close()

	var paid []ActivityEntry
	for _, e := range pending {
		left := e.Kcal - e.CreditedKcal
		got := 0
		for i := range debts {
			if left == 0 {
				break
			}
			take := min(left, debts[i].left)
			if take <= 0 {
				continue
			}
			// activity_id lets DeleteActivity give the credit back.
			if _, err := tx.Exec(ctx, `INSERT INTO day_adjustments (tg_user_id, day, delta_kcal, reason, activity_id)
				VALUES ($1, $2::date, $3, $4, $5)`, tgUserID, debts[i].day, take,
				fmt.Sprintf("burn:%s:%d", e.Kind, e.Minutes), e.ID); err != nil {
				return nil, fmt.Errorf("credit activity: %w", err)
			}
			debts[i].left -= take
			left -= take
			got += take
		}
		if got == 0 {
			break // the debt is paid off
		}
		if _, err := tx.Exec(ctx, `UPDATE activity_entries SET credited_kcal = credited_kcal + $2 WHERE id = $1`,
			e.ID, got); err != nil {
			return nil, fmt.Errorf("credit activity: %w", err)
		}
		e.CreditedKcal = got
		paid = append(paid, e)
	}
	if err := tx.Commit(ctx); err != nil {
		return nil, fmt.Errorf("credit activity: %w", err)
	}
	return paid, nil
}

// lockUserToday locks the user's row for the rest of tx (serialising the bank's writers: carry,
// repayment, re-spread) and returns today: the given civil date, or the user's own in SQL.
func lockUserToday(ctx context.Context, tx pgx.Tx, tgUserID int64, today *time.Time) (time.Time, error) {
	if today != nil {
		return *today, lockUser(ctx, tx, tgUserID)
	}
	var t time.Time
	err := tx.QueryRow(ctx, `SELECT (NOW() AT TIME ZONE timezone)::date FROM users
		WHERE tg_user_id = $1 FOR UPDATE`, tgUserID).Scan(&t)
	if errors.Is(err, pgx.ErrNoRows) {
		return time.Time{}, ErrUserNotFound
	}
	return t, err
}

// lockUser locks the user's row for the rest of tx. NO KEY UPDATE conflicts with itself and with the
// bot's FOR UPDATE, so the bank's writers still go one at a time, while inserts that merely reference
// the user (a meal, a glass of water) are not held up.
func lockUser(ctx context.Context, tx pgx.Tx, tgUserID int64) error {
	var one int
	err := tx.QueryRow(ctx, `SELECT 1 FROM users WHERE tg_user_id = $1 FOR NO KEY UPDATE`, tgUserID).Scan(&one)
	if errors.Is(err, pgx.ErrNoRows) {
		return ErrUserNotFound
	}
	return err
}

// AdjustmentsFrom is UpcomingAdjustments with today given by the caller: the net corrections of
// [today, today+days) with a non-zero sum, nearest first.
func (s *Store) AdjustmentsFrom(ctx context.Context, tgUserID int64, today time.Time, days int) ([]DayAdjustment, error) {
	if days <= 0 {
		days = 14
	}
	rows, err := s.pool.Query(ctx, `
		SELECT day, SUM(delta_kcal)::int, COUNT(*)::int, ARRAY_AGG(DISTINCT COALESCE(reason, ''))
		FROM day_adjustments
		WHERE tg_user_id = $1 AND day >= $2::date AND day < $2::date + $3::int
		GROUP BY day
		HAVING SUM(delta_kcal) <> 0
		ORDER BY day
	`, tgUserID, today, days)
	if err != nil {
		return nil, fmt.Errorf("adjustments from: %w", err)
	}
	defer rows.Close()
	var out []DayAdjustment
	for rows.Next() {
		var a DayAdjustment
		if err := rows.Scan(&a.Day, &a.DeltaKcal, &a.Entries, &a.Reasons); err != nil {
			return nil, fmt.Errorf("adjustments from: %w", err)
		}
		out = append(out, a)
	}
	return out, rows.Err()
}

// AdjustmentOn is the net correction of one calendar day.
func (s *Store) AdjustmentOn(ctx context.Context, tgUserID int64, day time.Time) (int, error) {
	var sum int
	if err := s.pool.QueryRow(ctx, `SELECT COALESCE(SUM(delta_kcal), 0)::int FROM day_adjustments
		WHERE tg_user_id = $1 AND day = $2::date`, tgUserID, day).Scan(&sum); err != nil {
		return 0, fmt.Errorf("adjustment on %s: %w", day.Format("2006-01-02"), err)
	}
	return sum, nil
}

// BankBalance is what a re-spread would lay out: the net of every correction from today on, and how
// many days carry a non-zero one; furthest is the last of them (zero when there is none).
func (s *Store) BankBalance(ctx context.Context, tgUserID int64, today time.Time) (total, days int, furthest time.Time, err error) {
	var last *time.Time
	err = s.pool.QueryRow(ctx, `
		SELECT COALESCE(SUM(net), 0)::int, COUNT(*) FILTER (WHERE net <> 0)::int, MAX(day) FILTER (WHERE net <> 0)
		FROM (SELECT day, SUM(delta_kcal) AS net FROM day_adjustments
		      WHERE tg_user_id = $1 AND day >= $2::date GROUP BY day) t
	`, tgUserID, today).Scan(&total, &days, &last)
	if err != nil {
		return 0, 0, time.Time{}, fmt.Errorf("bank balance: %w", err)
	}
	if last != nil {
		furthest = *last
	}
	return total, days, furthest, nil
}

// ErrAlreadyCarried: the source day of a carry-over has been carried before.
var ErrAlreadyCarried = errors.New("this day was already carried over")

// DayDelta is one correction to write on a calendar day.
type DayDelta struct {
	Day       time.Time // civil date
	DeltaKcal int
}

// ApplyCarry writes the rows of a carry-over under reason in one transaction, refusing with
// ErrAlreadyCarried when a row with that reason exists — checked under the user's row lock, so two taps
// cannot carry a day twice.
func (s *Store) ApplyCarry(ctx context.Context, tgUserID int64, reason string, rows []DayDelta) error {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return fmt.Errorf("apply carry: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err := lockUser(ctx, tx, tgUserID); err != nil {
		return fmt.Errorf("apply carry: %w", err)
	}
	var done bool
	if err := tx.QueryRow(ctx, `SELECT EXISTS (SELECT 1 FROM day_adjustments WHERE tg_user_id = $1 AND reason = $2)`,
		tgUserID, reason).Scan(&done); err != nil {
		return fmt.Errorf("apply carry: %w", err)
	}
	if done {
		return ErrAlreadyCarried
	}
	for _, r := range rows {
		if r.DeltaKcal == 0 {
			continue
		}
		if _, err := tx.Exec(ctx, `INSERT INTO day_adjustments (tg_user_id, day, delta_kcal, reason)
			VALUES ($1, $2::date, $3, $4)`, tgUserID, r.Day, r.DeltaKcal, reason); err != nil {
			return fmt.Errorf("apply carry on %s: %w", r.Day.Format("2006-01-02"), err)
		}
	}
	if err := tx.Commit(ctx); err != nil {
		return fmt.Errorf("apply carry: %w", err)
	}
	return nil
}

// RepayDebtForActivity is RepayDebt for one logged workout: the credit goes against the days of
// [today, today+horizon) whose target was lowered, nearest first, never more than a day owes, every
// row tagged with the workout (day_adjustments.activity_id) so DeleteActivity can give it back, and the
// workout's credited_kcal grows by what landed. It never creates a surplus. Returns the kcal applied.
func (s *Store) RepayDebtForActivity(ctx context.Context, tgUserID, activityID int64, kcal int, today time.Time, horizonDays int, reason string) (int, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return 0, fmt.Errorf("repay debt: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err := lockUser(ctx, tx, tgUserID); err != nil {
		return 0, fmt.Errorf("repay debt: %w", err)
	}
	var one int
	err = tx.QueryRow(ctx, `SELECT 1 FROM activity_entries WHERE id = $1 AND tg_user_id = $2 AND `+liveActivity+`
		FOR UPDATE`, activityID, tgUserID).Scan(&one)
	if errors.Is(err, pgx.ErrNoRows) {
		return 0, ErrActivityNotFound
	}
	if err != nil {
		return 0, fmt.Errorf("repay debt: %w", err)
	}
	applied, err := repayTx(ctx, tx, tgUserID, activityID, kcal, today, horizonDays, reason)
	if err != nil {
		return 0, err
	}
	if err := tx.Commit(ctx); err != nil {
		return 0, fmt.Errorf("repay debt: %w", err)
	}
	return applied, nil
}

// repayTx is the body of RepayDebtForActivity inside a transaction that holds the user's row lock.
func repayTx(ctx context.Context, tx pgx.Tx, tgUserID, activityID int64, kcal int, today time.Time, horizonDays int, reason string) (int, error) {
	if kcal <= 0 {
		return 0, nil
	}
	if horizonDays <= 0 {
		horizonDays = 14
	}
	rows, err := tx.Query(ctx, `SELECT day, SUM(delta_kcal)::int FROM day_adjustments
		WHERE tg_user_id = $1 AND day >= $2::date AND day < $2::date + $3::int
		GROUP BY day HAVING SUM(delta_kcal) < 0 ORDER BY day`, tgUserID, today, horizonDays)
	if err != nil {
		return 0, fmt.Errorf("repay debt: %w", err)
	}
	var debts []DayDelta
	for rows.Next() {
		var d DayDelta
		if err := rows.Scan(&d.Day, &d.DeltaKcal); err != nil {
			rows.Close()
			return 0, fmt.Errorf("repay debt: %w", err)
		}
		debts = append(debts, d)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return 0, fmt.Errorf("repay debt: %w", err)
	}
	left, applied := kcal, 0
	for _, d := range debts {
		if left <= 0 {
			break
		}
		take := min(-d.DeltaKcal, left)
		if _, err := tx.Exec(ctx, `INSERT INTO day_adjustments (tg_user_id, day, delta_kcal, reason, activity_id)
			VALUES ($1, $2::date, $3, $4, $5)`, tgUserID, d.Day, take, reason, activityID); err != nil {
			return applied, fmt.Errorf("repay debt on %s: %w", d.Day.Format("2006-01-02"), err)
		}
		applied += take
		left -= take
	}
	if applied > 0 {
		if _, err := tx.Exec(ctx, `UPDATE activity_entries SET credited_kcal = credited_kcal + $2 WHERE id = $1`,
			activityID, applied); err != nil {
			return applied, fmt.Errorf("repay debt: %w", err)
		}
	}
	return applied, nil
}

// Repay says against which debt a recorded workout pays: the one standing on [Today, Today+Horizon).
type Repay struct {
	Today   time.Time // civil date in the user's zone
	Horizon int
}

// RecordActivity puts a workout into the journal and, with repay, pays the debt standing now with it
// (RepayDebtForActivity) — in one transaction. A workout with an external id is recorded once per
// (source, external id): a repeat changes nothing and returns the stored one with inserted = false —
// also after the workout was deleted, when the stored one is its tombstone (ActivityEntry.Deleted).
func (s *Store) RecordActivity(ctx context.Context, tgUserID int64, e ActivityEntry, repay *Repay) (ActivityEntry, bool, error) {
	if e.Kind == DeletedActivityKind {
		return ActivityEntry{}, false, fmt.Errorf("record activity: %q is the kind of a deleted workout", e.Kind)
	}
	if e.DoneAt.IsZero() {
		e.DoneAt = time.Now()
	}
	if e.Source == "" {
		e.Source = "manual"
	}
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return ActivityEntry{}, false, fmt.Errorf("record activity: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err := lockUser(ctx, tx, tgUserID); err != nil {
		return ActivityEntry{}, false, fmt.Errorf("record activity: %w", err)
	}
	saved, err := scanActivity(tx.QueryRow(ctx, `
		INSERT INTO activity_entries (tg_user_id, done_at, kind, title, minutes, kcal, credited_kcal, source, external_id, km)
		VALUES ($1, $2, $3, $4, $5, $6, 0, $7, NULLIF($8, ''), $9)
		ON CONFLICT (tg_user_id, source, external_id) WHERE external_id IS NOT NULL DO NOTHING
		RETURNING `+activityCols,
		tgUserID, e.DoneAt, e.Kind, e.Title, e.Minutes, e.Kcal, e.Source, e.ExternalID, e.Km))
	if errors.Is(err, pgx.ErrNoRows) && e.ExternalID != "" {
		existing, err := scanActivity(tx.QueryRow(ctx, `SELECT `+activityCols+` FROM activity_entries
			WHERE tg_user_id = $1 AND source = $2 AND external_id = $3`, tgUserID, e.Source, e.ExternalID))
		if err != nil {
			return ActivityEntry{}, false, fmt.Errorf("record activity: read the stored one: %w", err)
		}
		return existing, false, nil
	}
	if err != nil {
		return ActivityEntry{}, false, fmt.Errorf("record activity: %w", err)
	}
	if repay != nil && saved.Kcal > 0 {
		applied, err := repayTx(ctx, tx, tgUserID, saved.ID, saved.Kcal, repay.Today, repay.Horizon,
			fmt.Sprintf("burn:%s:%d", saved.Kind, saved.Minutes))
		if err != nil {
			return ActivityEntry{}, false, err
		}
		saved.CreditedKcal = applied
	}
	if err := tx.Commit(ctx); err != nil {
		return ActivityEntry{}, false, fmt.Errorf("record activity: %w", err)
	}
	return saved, true, nil
}

// DeleteActivity removes a workout and gives back the debt it repaid: the rows it wrote
// (day_adjustments.activity_id) go, so the days it paid for owe again. A workout logged by the bot
// before rows were tagged is matched by its reason and moment instead (RepayDebt wrote them right
// before the journal entry), and only when they add up to its credit exactly. A workout imported from
// a health store leaves its tombstone (DeletedActivityKind) so that a later import of the same record
// is a duplicate; one typed in is deleted outright. Returns the deleted workout and the kcal given back;
// ErrActivityNotFound for a foreign, unknown or already deleted id.
func (s *Store) DeleteActivity(ctx context.Context, tgUserID, activityID int64) (ActivityEntry, int, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return ActivityEntry{}, 0, fmt.Errorf("delete activity: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err := lockUser(ctx, tx, tgUserID); err != nil {
		return ActivityEntry{}, 0, fmt.Errorf("delete activity: %w", err)
	}
	var createdAt time.Time
	var e ActivityEntry
	err = tx.QueryRow(ctx, `SELECT `+activityCols+`, created_at FROM activity_entries
		WHERE id = $1 AND tg_user_id = $2 AND `+liveActivity+` FOR UPDATE`, activityID, tgUserID).Scan(
		&e.ID, &e.DoneAt, &e.Kind, &e.Title, &e.Minutes, &e.Kcal, &e.CreditedKcal, &e.Source, &e.ExternalID, &e.Km, &createdAt)
	if errors.Is(err, pgx.ErrNoRows) {
		return ActivityEntry{}, 0, ErrActivityNotFound
	}
	if err != nil {
		return ActivityEntry{}, 0, fmt.Errorf("delete activity: %w", err)
	}

	var given int
	if err := tx.QueryRow(ctx, `WITH gone AS (
			DELETE FROM day_adjustments WHERE tg_user_id = $1 AND activity_id = $2 RETURNING delta_kcal
		) SELECT COALESCE(SUM(delta_kcal), 0)::int FROM gone`, tgUserID, activityID).Scan(&given); err != nil {
		return ActivityEntry{}, 0, fmt.Errorf("delete activity: %w", err)
	}
	if given == 0 && e.CreditedKcal > 0 {
		legacy, err := legacyRepayment(ctx, tx, tgUserID, e, createdAt)
		if err != nil {
			return ActivityEntry{}, 0, err
		}
		given = legacy
	}
	if e.ExternalID != "" {
		// The health store still holds the record and the app re-reads the last days on every sync.
		_, err = tx.Exec(ctx, `UPDATE activity_entries
			SET kind = $2, title = '', minutes = 0, kcal = 0, credited_kcal = 0, km = 0 WHERE id = $1`,
			activityID, DeletedActivityKind)
	} else {
		_, err = tx.Exec(ctx, `DELETE FROM activity_entries WHERE id = $1`, activityID)
	}
	if err != nil {
		return ActivityEntry{}, 0, fmt.Errorf("delete activity: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return ActivityEntry{}, 0, fmt.Errorf("delete activity: %w", err)
	}
	return e, given, nil
}

// legacyRepayment deletes the untagged repayment rows of a workout the bot logged (RepayDebt, then
// LogActivity, seconds apart) when they add up to its credit exactly; 0 when they cannot be told apart.
func legacyRepayment(ctx context.Context, tx pgx.Tx, tgUserID int64, e ActivityEntry, createdAt time.Time) (int, error) {
	rows, err := tx.Query(ctx, `SELECT id, delta_kcal FROM day_adjustments
		WHERE tg_user_id = $1 AND activity_id IS NULL AND reason = $2 AND delta_kcal > 0
		  AND created_at BETWEEN $3::timestamptz - interval '10 seconds' AND $3::timestamptz + interval '1 second'`,
		tgUserID, fmt.Sprintf("burn:%s:%d", e.Kind, e.Minutes), createdAt)
	if err != nil {
		return 0, fmt.Errorf("delete activity: legacy rows: %w", err)
	}
	var ids []int64
	sum := 0
	for rows.Next() {
		var id int64
		var delta int
		if err := rows.Scan(&id, &delta); err != nil {
			rows.Close()
			return 0, fmt.Errorf("delete activity: legacy rows: %w", err)
		}
		ids = append(ids, id)
		sum += delta
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return 0, fmt.Errorf("delete activity: legacy rows: %w", err)
	}
	if len(ids) == 0 || sum != e.CreditedKcal {
		return 0, nil
	}
	if _, err := tx.Exec(ctx, `DELETE FROM day_adjustments WHERE id = ANY($1)`, ids); err != nil {
		return 0, fmt.Errorf("delete activity: legacy rows: %w", err)
	}
	return sum, nil
}
