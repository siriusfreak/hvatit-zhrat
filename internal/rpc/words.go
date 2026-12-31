package rpc

import (
	"context"
	"fmt"
	"strconv"
	"strings"

	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
	"github.com/siriusfreak/hvatit-zhrat/internal/views"
)

// activityMessage is the answer to a logged workout (views.ActivityMessage, the bot's words) in the language of
// the call.
func activityMessage(ctx context.Context, earned, repaid, debtBefore int) string {
	l := i18n.From(ctx)
	kcal := func(n int) string { return l.Unit(n, "ккал", "kcal") }
	if debtBefore <= 0 {
		return i18n.Trf(ctx, "Записал %s движения. Долга нет, так что норма не меняется, но в расчёт веса это войдёт.",
			"Logged %s of activity. There's no debt, so the target stays the same, but it counts toward your weight estimate.",
			kcal(earned))
	}
	left := debtBefore - repaid
	msg := i18n.Trf(ctx, "−%s долга.", "−%s of debt.", kcal(repaid))
	if repaid < earned {
		msg += i18n.Trf(ctx, " Насчитал %s, но долга оставалось только %s — остальное в норму не добавляю, в расчёт веса оно войдёт.",
			" Counted %s, but only %s of debt was left — the rest doesn't go to the target, it counts toward your weight estimate.",
			kcal(earned), kcal(repaid))
	}
	if left > 0 {
		return msg + i18n.Trf(ctx, " Осталось долга %s.", " %s of debt left.", kcal(left))
	}
	return msg + i18n.Tr(ctx, " ✅ Долг закрыт.", " ✅ Debt cleared.")
}

// pickEn is ru, or en for an English call when there is one (the views' errors carry both).
func pickEn(ctx context.Context, ru, en string) string {
	if en != "" && i18n.From(ctx) == i18n.EN {
		return en
	}
	return ru
}

// activityName is a.Name in the language of the call.
func activityName(ctx context.Context, a profile.Activity) string {
	if en, ok := profile.ActivityEN[a.Kind]; ok && i18n.From(ctx) == i18n.EN {
		return en.Name
	}
	return a.Name
}

// activityTitle is a.Title() in the language of the call: «Ходьба (5 км/ч)» / «Walking (5 km/h)».
func activityTitle(ctx context.Context, a profile.Activity) string {
	en, ok := profile.ActivityEN[a.Kind]
	if i18n.From(ctx) != i18n.EN || !ok {
		return a.Title()
	}
	var pace string
	switch a.Unit() {
	case profile.UnitDistance:
		pace = strconv.FormatFloat(a.SpeedKmh, 'f', -1, 64) + " km/h"
	case profile.UnitFloors:
		pace = fmt.Sprintf("%.0f m/min vertical", profile.ClimbMetresPerMinute(a))
	default:
		pace = en.Pace
	}
	if pace == "" {
		return en.Name
	}
	return en.Name + " (" + pace + ")"
}

// workoutTitle is views.WorkoutTitle in the language of the call: the workout's own title, else its kind's name,
// else «Тренировка» / «Workout».
func workoutTitle(ctx context.Context, title, kind string) string {
	if i18n.From(ctx) != i18n.EN || strings.TrimSpace(title) != "" {
		return views.WorkoutTitle(title, kind)
	}
	if en, ok := profile.ActivityEN[kind]; ok {
		return en.Name
	}
	if _, ok := profile.ActivityByKind(kind); ok {
		return views.WorkoutTitle(title, kind)
	}
	return "Workout"
}
