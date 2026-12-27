package bot

import (
	"context"
	"fmt"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// Voice messages become text and then take the ordinary path — so speaking
// works everywhere typing does: logging a meal, answering a clarifying
// question, closing a photo window, even saying a command out loud. Nothing
// downstream knows the message arrived as audio.

// maxVoiceSeconds guards against someone forwarding an hour-long podcast.
const maxVoiceSeconds = 15 * 60

// speechIn returns the audio attached to a message, if any.
func speechIn(msg *Message) (fileID, filename string, seconds int, ok bool) {
	switch {
	case msg.Voice != nil && msg.Voice.FileID != "":
		return msg.Voice.FileID, "voice.ogg", msg.Voice.Duration, true
	case msg.VideoNote != nil && msg.VideoNote.FileID != "":
		return msg.VideoNote.FileID, "note.mp4", msg.VideoNote.Duration, true
	case msg.Audio != nil && msg.Audio.FileID != "":
		name := strings.TrimSpace(msg.Audio.FileName)
		if name == "" {
			name = "audio.mp3"
		}
		return msg.Audio.FileID, name, msg.Audio.Duration, true
	}
	return "", "", 0, false
}

// transcribeInto replaces a voice message's (absent) text with what was
// said, so the rest of the routing treats it as typed. It returns false only
// when there WAS speech that could not be turned into text — the user has
// been told why, and the update should be dropped.
func (s *Service) transcribeInto(ctx context.Context, msg *Message) bool {
	fileID, filename, seconds, ok := speechIn(msg)
	if !ok {
		return true
	}
	if s.whisper == nil {
		s.replyHTML(ctx, msg.Chat.ID, msg.MessageID,
			"🎤 Распознавание голоса сейчас выключено — напиши текстом.")
		return false
	}
	if seconds > maxVoiceSeconds {
		s.replyHTML(ctx, msg.Chat.ID, msg.MessageID, fmt.Sprintf(
			"🎤 Запись длинная (%d мин) — расшифровываю не длиннее %d минут. Скажи короче.",
			seconds/60, maxVoiceSeconds/60))
		return false
	}

	_ = s.tg.SendChatAction(ctx, msg.Chat.ID, "typing")
	dlCtx, cancel := context.WithTimeout(ctx, 60*time.Second)
	data, _, err := s.tg.DownloadFile(dlCtx, fileID)
	cancel()
	if err != nil {
		s.logger.Error("VOICE NOT DOWNLOADED", "user", msg.From.ID, "err", err)
		s.replyPlain(ctx, msg.Chat.ID, msg.MessageID, "⚠ Не смог скачать запись: "+err.Error())
		return false
	}

	tctx, cancel := context.WithTimeout(ctx, 3*time.Minute)
	defer cancel()
	start := time.Now()
	text, err := s.whisper.Transcribe(tctx, data, filename)
	if err != nil {
		s.logger.Error("VOICE NOT TRANSCRIBED — speech-to-text unavailable",
			"user", msg.From.ID, "seconds", seconds, "bytes", len(data), "err", err)
		s.replyHTML(ctx, msg.Chat.ID, msg.MessageID,
			"🎤 Не смог разобрать запись: "+telegram.EscapeHTML(err.Error())+"\nПовтори голосом или напиши текстом.")
		return false
	}
	s.logger.Info("voice transcribed", "user", msg.From.ID, "seconds", seconds,
		"bytes", len(data), "chars", len([]rune(text)), "latency_ms", time.Since(start).Milliseconds())

	// Show what was heard. A mis-heard word otherwise silently becomes a
	// wrong diary entry, and the user would have no idea where it came from.
	s.replyHTML(ctx, msg.Chat.ID, msg.MessageID, "🎤 <i>"+telegram.EscapeHTML(text)+"</i>")

	// A caption alongside audio is rare but possible; keep both.
	if c := strings.TrimSpace(msg.Caption); c != "" {
		text = c + " " + text
	}
	msg.Text = text
	return true
}
