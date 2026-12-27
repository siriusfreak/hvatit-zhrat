package views

import (
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
	"github.com/siriusfreak/hvatit-zhrat/internal/progress"
)

// Report assembles the progress report the bot's /progress draws (internal/bot/progress.go
// progressChart): the finished days of the period against the BASE target (adjustments are not part of
// the norm there), maintenance from today's profile, the activity multiplier for the footnote.
func Report(period progress.Period, days []progress.Day, user domain.User) progress.Report {
	return progress.Build(period, days, float64(user.Targets.Kcal),
		profile.Maintenance(user.Profile), user.Profile.Activity)
}

// ReportCaption is the bot's caption of the report as plain text, without the bot's command hint
// (the app has a profile screen, not /profile).
func ReportCaption(r progress.Report) string {
	return strings.ReplaceAll(PlainText(r.Caption()), " — /profile:", ":")
}

// ReportRange is the calendar span the store loads for a report: the period's finished days up to
// yesterday (today is never part of a report).
func ReportRange(period progress.Period, today time.Time) (from, to time.Time) {
	to = Date(today).AddDate(0, 0, -1)
	return to.AddDate(0, 0, -(period.Days() - 1)), to
}
