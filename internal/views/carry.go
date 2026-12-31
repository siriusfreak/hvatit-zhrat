package views

import (
	"fmt"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
)

// Carry-over (the bot's /carryover, internal/bot/commands.go yesterdayCarry and doCarryover): yesterday's
// surplus lowers the next days' targets, a banked deficit raises them. A deficit is carried at most this
// share of the base target (a skipped or sick day must not become a binge budget), only when the day
// looks actually logged, and never for crumbs.
const (
	CarryDeficitCapFrac    = 0.25
	CarryDeficitMinEntries = 2
	CarryMinKcal           = 50
	CarryDefaultDays       = 3
	CarryMaxDays           = 14
)

// CarrySkip says why nothing can be carried.
type CarrySkip int

const (
	CarryPossible            CarrySkip = iota // the plan can be applied
	CarrySkipNoTargets                        // no daily target to compare with
	CarrySkipAlreadyCarried                   // a carry:<yesterday> row exists
	CarrySkipNoEntries                        // nothing was logged yesterday
	CarrySkipIncompleteDay                    // a deficit with fewer than 2 entries: probably not fully logged
	CarrySkipWithinTolerance                  // |balance| < 50 kcal
)

// CarryInput is yesterday as the store sees it.
type CarryInput struct {
	Yesterday      time.Time // civil date of the source day
	BaseKcal       int       // users.daily_kcal; 0 = no targets
	AlreadyCarried bool      // a day_adjustments row with CarryReason(Yesterday) exists
	Entries        int       // meals logged yesterday
	EatenKcal      float64   // what they add up to
	AdjustmentKcal int       // yesterday's own corrections (its effective target)
}

// CarryPlan is what ApplyCarry would do with yesterday's balance.
type CarryPlan struct {
	SourceDate time.Time
	Reason     string // "carry:YYYY-MM-DD", the idempotency tag of the rows
	Amount     int    // magnitude to redistribute
	Deficit    bool   // true: raise the next days' targets; false: lower them
	CappedFrom int    // the deficit before the cap; 0 = not capped
	Skip       CarrySkip
	EatenKcal  int // round(eaten)
	TargetKcal int // base + yesterday's adjustment
	Balance    int // EatenKcal − TargetKcal
}

// CarryReason is the reason tag of the rows a carry of day writes.
func CarryReason(day time.Time) string { return "carry:" + Date(day).Format("2006-01-02") }

// PlanCarry computes yesterday's carry-over exactly as the bot does: the same checks in the same order,
// the balance against yesterday's effective target, the deficit capped at 25 % of the base target.
func PlanCarry(in CarryInput) CarryPlan {
	p := CarryPlan{SourceDate: Date(in.Yesterday), Reason: CarryReason(in.Yesterday)}
	if in.BaseKcal <= 0 {
		p.Skip = CarrySkipNoTargets
		return p
	}
	if in.AlreadyCarried {
		p.Skip = CarrySkipAlreadyCarried
		return p
	}
	if in.Entries == 0 {
		p.Skip = CarrySkipNoEntries
		return p
	}
	p.EatenKcal = roundHalfUp(in.EatenKcal)
	p.TargetKcal = in.BaseKcal + in.AdjustmentKcal
	p.Balance = p.EatenKcal - p.TargetKcal
	switch {
	case p.Balance >= CarryMinKcal:
		p.Amount = p.Balance
	case p.Balance <= -CarryMinKcal:
		if in.Entries < CarryDeficitMinEntries {
			p.Skip = CarrySkipIncompleteDay
			return p
		}
		p.Deficit = true
		p.Amount = -p.Balance
		if limit := int(float64(in.BaseKcal)*CarryDeficitCapFrac + 0.5); p.Amount > limit {
			p.CappedFrom = p.Amount
			p.Amount = limit
		}
	default:
		p.Skip = CarrySkipWithinTolerance
	}
	return p
}

// Possible reports whether the plan can be applied.
func (p CarryPlan) Possible() bool { return p.Skip == CarryPossible && p.Amount > 0 }

// Signed is the amount with the API's sign: positive for a surplus (lowers the next days), negative
// for a deficit (raises them).
func (p CarryPlan) Signed() int {
	if p.Deficit {
		return -p.Amount
	}
	return p.Amount
}

// SkipMessage explains in Russian why the plan cannot be applied ("" when it can): the bot's words.
func (p CarryPlan) SkipMessage() string {
	switch p.Skip {
	case CarrySkipNoTargets:
		return "Сначала задайте дневную норму в профиле — без неё не с чем сравнивать."
	case CarrySkipAlreadyCarried:
		return "Вчерашний баланс уже перенесён."
	case CarrySkipNoEntries:
		return "За вчера записей нет — переносить нечего."
	case CarrySkipIncompleteDay:
		return "Вчера всего одна запись — похоже, день записан не полностью, недобор не переношу."
	case CarrySkipWithinTolerance:
		return fmt.Sprintf("Вчера вышло почти по норме (%s при цели %s) — переносить нечего.",
			KcalString(p.EatenKcal), KcalString(p.TargetKcal))
	}
	return ""
}

// SkipMessageIn is SkipMessage in l: the app's words, Russian ones as the bot's.
func (p CarryPlan) SkipMessageIn(l i18n.Lang) string {
	if l != i18n.EN {
		return p.SkipMessage()
	}
	switch p.Skip {
	case CarrySkipNoTargets:
		return "Set a daily target in your profile first — there's nothing to compare with yet."
	case CarrySkipAlreadyCarried:
		return "Yesterday's balance has already been carried over."
	case CarrySkipNoEntries:
		return "Nothing was logged yesterday — nothing to carry over."
	case CarrySkipIncompleteDay:
		return "Only one entry yesterday — the day looks incomplete, so I won't carry the shortfall."
	case CarrySkipWithinTolerance:
		return fmt.Sprintf("Yesterday was close to target (%s against %s) — nothing to carry over.",
			l.Unit(p.EatenKcal, "ккал", "kcal"), l.Unit(p.TargetKcal, "ккал", "kcal"))
	}
	return ""
}

// DayDelta is one correction a plan writes: Offset days after today (0 = today).
type DayDelta struct {
	Offset int
	Delta  int
}

// CarryRows spreads the plan over days days starting today, as evenly as possible: the first
// amount mod days days get one kcal more, zero shares are skipped. A surplus lowers the targets
// (negative deltas), a deficit raises them.
func CarryRows(p CarryPlan, days int) []DayDelta {
	if days < 1 || p.Amount <= 0 {
		return nil
	}
	sign := -1
	if p.Deficit {
		sign = 1
	}
	base := p.Amount / days
	rem := p.Amount - base*days
	out := make([]DayDelta, 0, days)
	for k := 0; k < days; k++ {
		amt := base
		if k < rem {
			amt++
		}
		if amt == 0 {
			continue
		}
		out = append(out, DayDelta{Offset: k, Delta: sign * amt})
	}
	return out
}

// CarryPerDay is the readable "≈X per day" of a spread: the amount divided up, rounded up.
func CarryPerDay(amount, days int) int {
	if days < 1 {
		return 0
	}
	return (amount + days - 1) / days
}
