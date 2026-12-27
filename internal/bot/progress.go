package bot

import (
	"context"
	"errors"
	"regexp"
	"strings"

	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
	"github.com/siriusfreak/hvatit-zhrat/internal/progress"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// Progress charts: calories day by day against the norm, and the weight the
// energy balance implies — for a week, a month or half a year. It is one
// photo message; the period buttons under it redraw it in place rather
// than stacking a new picture per tap.

// errNoTargets: there is no norm to draw the bars against.
var errNoTargets = errors.New("no daily targets")

const progressFile = "progress.png"

// progressRows groups the period buttons: weeks, months, the long view.
var progressRows = [][]progress.Period{
	{progress.Week, progress.TwoWeeks, progress.ThreeWeeks},
	{progress.Month, progress.TwoMonths, progress.ThreeMonths},
	{progress.HalfYear, progress.Year},
}

func progressKeyboard(current progress.Period) *telegram.InlineKeyboardMarkup {
	kb := &telegram.InlineKeyboardMarkup{}
	for _, periods := range progressRows {
		row := make([]telegram.InlineKeyboardButton, 0, len(periods))
		for _, p := range periods {
			label := p.Title()
			if p == current {
				label = "✓ " + label
			}
			row = append(row, telegram.InlineKeyboardButton{Text: label, CallbackData: "progress:" + string(p)})
		}
		kb.InlineKeyboard = append(kb.InlineKeyboard, row)
	}
	return kb
}

// weightQuestion is «сколько (кг) я сбросил(а) (за месяц)» and its kin: the
// question the charts answer. The nutritionist has no numbers for it.
var weightQuestion = regexp.MustCompile(`^(?:сколько|насколько|на сколько)(?: кг| килограммов| кило)?(?: я)? (?:сбросил|скинул|похудел|потерял)а?(?: кг| килограммов| кило)?(?: (.+))?$`)

// progressCommand recognises a chart request in words — «график за месяц»,
// «прогресс за последние 3 недели», «сколько я сбросил за полгода?» — and
// turns it into the command. The bare words are plain button aliases
// (buttonToCommand).
func progressCommand(text string) (string, bool) {
	t := strings.ToLower(strings.TrimSpace(strings.TrimRight(text, ".!?")))
	for _, w := range []string{"графики", "график", "прогресс", "статистика"} {
		rest, ok := strings.CutPrefix(t, w)
		if !ok || !strings.HasPrefix(rest, " ") {
			continue
		}
		if p, ok := progress.ParsePeriod(rest); ok {
			return "/progress " + string(p), true
		}
	}
	if m := weightQuestion.FindStringSubmatch(strings.Join(strings.Fields(t), " ")); m != nil {
		if m[1] == "" {
			// No span named: everything there is (the longest view starts
			// at the first record anyway).
			return "/progress " + string(progress.Year), true
		}
		if p, ok := progress.ParsePeriod(m[1]); ok {
			return "/progress " + string(p), true
		}
	}
	return "", false
}

// progressChart builds the user's report for the period and draws it.
func (s *Service) progressChart(ctx context.Context, userID int64, period progress.Period) (png []byte, caption string, err error) {
	if err := s.ensureUser(ctx, userID); err != nil {
		return nil, "", err
	}
	user, err := s.store.GetUser(ctx, userID)
	if err != nil {
		return nil, "", err
	}
	if !user.Targets.IsSet() {
		return nil, "", errNoTargets
	}
	rows, err := s.store.DailyTotals(ctx, userID, period.Days())
	if err != nil {
		return nil, "", err
	}
	days := make([]progress.Day, len(rows))
	for i, r := range rows {
		days[i] = progress.Day{Date: r.Day, Entries: r.Entries, Kcal: r.Kcal, BurnKcal: r.BurnKcal}
	}
	report := progress.Build(period, days, float64(user.Targets.Kcal),
		profile.Maintenance(user.Profile), user.Profile.Activity)
	png, err = progress.Render(report)
	if err != nil {
		return nil, "", err
	}
	return png, report.Caption(), nil
}

// cmdProgress answers /progress [неделя|месяц|полгода] with a fresh chart.
func (s *Service) cmdProgress(ctx context.Context, chatID, replyTo, userID int64, args string) {
	period := progress.Week
	if p, ok := progress.ParsePeriod(strings.ToLower(strings.TrimSpace(args))); ok {
		period = p
	}
	_ = s.tg.SendChatAction(ctx, chatID, "upload_photo")
	png, caption, err := s.progressChart(ctx, userID, period)
	if err != nil {
		s.progressFailed(ctx, chatID, replyTo, userID, err)
		return
	}
	if _, err := s.tg.SendPhoto(ctx, chatID, png, progressFile, caption, telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      progressKeyboard(period),
	}); err != nil {
		s.progressFailed(ctx, chatID, replyTo, userID, err)
	}
}

// handleProgressCallback redraws the chart under the pressed period button.
func (s *Service) handleProgressCallback(ctx context.Context, cb *CallbackQuery) {
	period, ok := progress.ParsePeriod(strings.TrimPrefix(cb.Data, "progress:"))
	if !ok || cb.Message == nil {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
	chatID, msgID := cb.Message.Chat.ID, cb.Message.MessageID
	png, caption, err := s.progressChart(ctx, cb.From.ID, period)
	if err != nil {
		s.progressFailed(ctx, chatID, msgID, cb.From.ID, err)
		return
	}
	err = s.tg.EditMessagePhoto(ctx, chatID, msgID, png, progressFile, caption, progressKeyboard(period))
	if err == nil || strings.Contains(err.Error(), "message is not modified") {
		return
	}
	// The message may be too old to edit, or gone. A tap must never be
	// silent: post the chart anew.
	s.logger.Warn("progress: edit failed, sending anew", "user", cb.From.ID, "err", err)
	if _, err := s.tg.SendPhoto(ctx, chatID, png, progressFile, caption, telegram.SendMessageOptions{
		ReplyMarkup: progressKeyboard(period),
	}); err != nil {
		s.progressFailed(ctx, chatID, msgID, cb.From.ID, err)
	}
}

func (s *Service) progressFailed(ctx context.Context, chatID, replyTo, userID int64, err error) {
	if errors.Is(err, errNoTargets) {
		s.replyHTML(ctx, chatID, replyTo, "Сначала задай дневную норму: /profile — без неё не с чем сравнивать.")
		return
	}
	s.logger.Warn("progress chart failed", "user", userID, "err", err)
	s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("⚠ Не смог нарисовать график: "+err.Error()))
}
