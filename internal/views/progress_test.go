package views

import (
	"strings"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
	"github.com/siriusfreak/hvatit-zhrat/internal/progress"
)

// The report is the bot's: progress.Build against the base norm and today's maintenance.
func TestReport(t *testing.T) {
	user := domain.User{Targets: exampleTargets, Profile: exampleProfile}
	today := time.Date(2026, 10, 9, 0, 0, 0, 0, time.UTC)
	from, to := ReportRange(progress.Week, today)
	if !to.Equal(today.AddDate(0, 0, -1)) || DaysBetween(from, to) != 6 {
		t.Fatalf("range %v – %v", from, to)
	}
	var days []progress.Day
	for i, k := range []float64{-1, 500, 1800, 2600, 1700, 1900, 2000} {
		d := progress.Day{Date: from.AddDate(0, 0, i)}
		if k >= 0 {
			d.Entries, d.Kcal = 3, k
		}
		days = append(days, d)
	}
	days[2].BurnKcal = 300
	r := Report(progress.Week, days, user)
	want := progress.Build(progress.Week, days, 2088, profile.Maintenance(exampleProfile), 1.4)
	if r.Counted != want.Counted || r.Balance != want.Balance || r.KgChange != want.KgChange || r.Norm != 2088 ||
		r.Maintenance != 2457 || len(r.Bars) != 7 {
		t.Errorf("report %+v", r)
	}
	caption := ReportCaption(r)
	if strings.ContainsAny(caption, "<>") || !strings.Contains(caption, "**Неделя:") {
		t.Errorf("caption %q", caption)
	}

	// No profile: the bars without an estimate, and the caption says why.
	noProfile := Report(progress.Week, days, domain.User{Targets: exampleTargets})
	if noProfile.HasEstimate() || noProfile.Maintenance != 0 || !strings.Contains(ReportCaption(noProfile), "заполни профиль") {
		t.Errorf("no profile: %+v", noProfile)
	}
}
