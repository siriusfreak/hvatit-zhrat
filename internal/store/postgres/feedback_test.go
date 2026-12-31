package postgres

import (
	"errors"
	"slices"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

func newReport(userID int64, cid string) NewFeedback {
	return NewFeedback{UserID: userID, ClientID: cid, Kind: "bug", Source: "settings", Text: "Не грузится фото",
		Diagnostics: []byte(`{"appVersion":"1.0.0"}`)}
}

// ofUser keeps the reports of one user: the list is the whole server's, and other tests write to it at once.
func ofUser(list []Feedback, userID int64) []int64 {
	var ids []int64
	for _, f := range list {
		if f.UserID == userID {
			ids = append(ids, f.ID)
		}
	}
	return ids
}

func TestFeedbackInsertLimitAndRepeat(t *testing.T) {
	s, ctx := testStore(t)
	acc := appUser(t, s, ctx, domain.AccessApproved)
	u := acc.UserID

	f, dup, err := s.InsertFeedback(ctx, newReport(u, "r-0"), 3, 24*time.Hour)
	if err != nil || dup || f.ID == 0 || f.Status != "new" || f.Kind != "bug" || f.Source != "settings" || f.DisplayName != acc.DisplayName ||
		f.Username != "anna" || string(f.Diagnostics) == "" || !f.CreatedAt.IsZero() || !f.StatusAt.IsZero() {
		t.Fatalf("first report %+v %v %v", f, dup, err)
	}
	// A repeat answers the stored one and spends nothing.
	again, dup, err := s.InsertFeedback(ctx, NewFeedback{UserID: u, ClientID: "r-0", Text: "другой"}, 3, 24*time.Hour)
	if err != nil || !dup || again.ID != f.ID || again.Text != "Не грузится фото" {
		t.Fatalf("repeat %+v %v %v", again, dup, err)
	}
	if got, err := s.FeedbackByClientID(ctx, u, "r-0"); err != nil || got.ID != f.ID {
		t.Fatalf("by client id %+v %v", got, err)
	}
	if _, err := s.FeedbackByClientID(ctx, u, "nope"); !errors.Is(err, ErrFeedbackNotFound) {
		t.Fatalf("unknown client id: %v", err)
	}
	created := time.Now().Add(-time.Hour).Truncate(time.Microsecond)
	for _, cid := range []string{"r-1", "r-2"} {
		nf := newReport(u, cid)
		nf.CreatedAt, nf.Diagnostics = created, nil
		got, _, err := s.InsertFeedback(ctx, nf, 3, 24*time.Hour)
		if err != nil || !got.CreatedAt.Equal(created) || got.Diagnostics != nil {
			t.Fatalf("%s: %+v %v", cid, got, err)
		}
	}
	if _, _, err := s.InsertFeedback(ctx, newReport(u, "r-3"), 3, 24*time.Hour); !errors.Is(err, ErrFeedbackLimit) {
		t.Fatalf("over the limit: %v", err)
	}
	if n, err := s.FeedbackSentSince(ctx, u, 24*time.Hour); err != nil || n != 3 {
		t.Fatalf("sent since %d %v", n, err)
	}
	// Reports of the day before do not count.
	mustExec(t, s, ctx, `UPDATE feedback SET received_at = NOW() - interval '25 hours' WHERE tg_user_id = $1 AND client_feedback_id = 'r-0'`, u)
	if _, _, err := s.InsertFeedback(ctx, newReport(u, "r-3"), 3, 24*time.Hour); err != nil {
		t.Fatalf("a day later: %v", err)
	}
	// A user who is gone.
	if _, _, err := s.InsertFeedback(ctx, newReport(-987654321987, "x"), 3, 24*time.Hour); !errors.Is(err, ErrUserNotFound) {
		t.Fatalf("no user: %v", err)
	}
}

func TestFeedbackListStatusAndPurge(t *testing.T) {
	s, ctx := testStore(t)
	a := appUser(t, s, ctx, domain.AccessApproved).UserID
	admin := appUser(t, s, ctx, domain.AccessApproved).UserID
	var ids []int64
	for _, cid := range []string{"l-1", "l-2", "l-3", "l-4"} {
		f, _, err := s.InsertFeedback(ctx, newReport(a, cid), 0, 24*time.Hour)
		if err != nil {
			t.Fatal(err)
		}
		ids = append(ids, f.ID)
	}
	list, err := s.ListFeedback(ctx, nil, 200, ids[3]+1)
	if got := ofUser(list, a); err != nil || !slices.Equal(got, []int64{ids[3], ids[2], ids[1], ids[0]}) {
		t.Fatalf("newest first %v %v", got, err)
	}
	if list, err := s.ListFeedback(ctx, nil, 1, ids[3]+1); err != nil || len(list) != 1 {
		t.Fatalf("limit %+v %v", list, err)
	}
	list, err = s.ListFeedback(ctx, nil, 200, ids[2])
	if got := ofUser(list, a); err != nil || !slices.Equal(got, []int64{ids[1], ids[0]}) {
		t.Fatalf("next page %v %v", got, err)
	}

	seen, err := s.SetFeedbackStatus(ctx, ids[0], "seen", admin)
	if err != nil || seen.Status != "seen" || seen.StatusBy != admin || seen.StatusAt.IsZero() {
		t.Fatalf("seen %+v %v", seen, err)
	}
	// The same status again keeps who did it first.
	if again, err := s.SetFeedbackStatus(ctx, ids[0], "seen", a); err != nil || again.StatusBy != admin || !again.StatusAt.Equal(seen.StatusAt) {
		t.Fatalf("seen again %+v %v", again, err)
	}
	if _, err := s.SetFeedbackStatus(ctx, ids[1], "done", admin); err != nil {
		t.Fatal(err)
	}
	back, err := s.SetFeedbackStatus(ctx, ids[0], "new", admin)
	if err != nil || back.Status != "new" || back.StatusBy != 0 || !back.StatusAt.IsZero() {
		t.Fatalf("back to new %+v %v", back, err)
	}
	if _, err := s.SetFeedbackStatus(ctx, 1<<60, "done", admin); !errors.Is(err, ErrFeedbackNotFound) {
		t.Fatalf("unknown id: %v", err)
	}
	if n, err := s.FeedbackNewCount(ctx); err != nil || n < 3 {
		t.Fatalf("new count %d %v", n, err)
	}
	done, err := s.ListFeedback(ctx, []string{"done"}, 200, ids[3]+1)
	if got := ofUser(done, a); err != nil || !slices.Equal(got, []int64{ids[1]}) {
		t.Fatalf("filter done %v %v", got, err)
	}

	// Retention: only reports in DONE older than the cutoff go, with their screenshots named.
	mustExec(t, s, ctx, `INSERT INTO uploads (tg_user_id, client_photo_id, sha256, object_key, mime, hint) VALUES ($1, 'feedback-l-2', 's', 'meals/a/shot.jpg', 'image/jpeg', 'feedback')`, a)
	mustExec(t, s, ctx, `UPDATE feedback SET screenshot_key = 'meals/a/shot.jpg', received_at = NOW() - interval '200 days' WHERE id = ANY($1)`, []int64{ids[1], ids[2]})
	n, shots, err := s.PurgeFeedback(ctx, time.Now().AddDate(0, 0, -180))
	if err != nil || n < 1 || !slices.Contains(shots, FeedbackScreenshot{UserID: a, Key: "meals/a/shot.jpg"}) {
		t.Fatalf("purge %d %+v %v", n, shots, err)
	}
	if _, err := s.FeedbackByID(ctx, ids[1]); !errors.Is(err, ErrFeedbackNotFound) {
		t.Fatalf("the old done report is still there: %v", err)
	}
	if _, err := s.FeedbackByID(ctx, ids[2]); err != nil {
		t.Fatalf("an old report not done stays: %v", err)
	}
	// The other (not done) report still names the screenshot: it is not released.
	if purge, err := s.ReleaseUpload(ctx, a, "meals/a/shot.jpg"); err != nil || purge {
		t.Fatalf("release of a key another report holds: %v %v", purge, err)
	}
	mustExec(t, s, ctx, `DELETE FROM feedback WHERE id = $1`, ids[2])
	if purge, err := s.ReleaseUpload(ctx, a, "meals/a/shot.jpg"); err != nil || !purge {
		t.Fatalf("release once no report holds it: %v %v", purge, err)
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM uploads WHERE tg_user_id = $1`, a); n != 0 {
		t.Fatalf("uploads row left: %d", n)
	}
}

// Deleting the account takes the reports and the screenshot's object; a merge moves them to the Telegram user.
func TestFeedbackDeletionAndMerge(t *testing.T) {
	s, ctx := testStore(t)
	victim := appUser(t, s, ctx, domain.AccessApproved).UserID
	mustExec(t, s, ctx, `INSERT INTO uploads (tg_user_id, client_photo_id, sha256, object_key, mime, hint) VALUES ($1, 'feedback-d-1', 's', 'meals/v/shot.jpg', 'image/jpeg', 'feedback')`, victim)
	nf := newReport(victim, "d-1")
	nf.ScreenshotKey, nf.ScreenshotW, nf.ScreenshotH = "meals/v/shot.jpg", 1080, 2340
	if f, _, err := s.InsertFeedback(ctx, nf, 0, time.Hour); err != nil || f.ScreenshotKey != "meals/v/shot.jpg" || f.ScreenshotW != 1080 {
		t.Fatalf("with a screenshot %+v %v", f, err)
	}
	if c, err := s.UserDataCounts(ctx, victim); err != nil || c.Photos != 0 {
		t.Fatalf("a screenshot is not a photo of the diary: %+v %v", c, err)
	}
	keys, err := s.DeleteUserData(ctx, victim)
	if err != nil || !slices.Equal(keys, []string{"meals/v/shot.jpg"}) {
		t.Fatalf("deletion keys %v %v", keys, err)
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM feedback WHERE tg_user_id = $1`, victim); n != 0 {
		t.Fatalf("reports left: %d", n)
	}

	// Merge: the app-only user's reports go to the Telegram user; a colliding id is renamed.
	into := seedUser(t, s, ctx)
	t.Cleanup(func() { cleanupUser(s, into) })
	from := appUser(t, s, ctx, domain.AccessApproved)
	if _, _, err := s.InsertFeedback(ctx, newReport(into, "same"), 0, time.Hour); err != nil {
		t.Fatal(err)
	}
	moved, _, err := s.InsertFeedback(ctx, newReport(from.UserID, "same"), 0, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	other, _, err := s.InsertFeedback(ctx, newReport(into, "marked"), 0, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := s.SetFeedbackStatus(ctx, other.ID, "seen", from.UserID); err != nil { // the app user is an administrator
		t.Fatal(err)
	}
	now := time.Now()
	hash := codeHash(uniq("fb-merge"))
	if err := s.InsertLinkCode(ctx, into, hash, now, now.Add(15*time.Minute), 3); err != nil {
		t.Fatal(err)
	}
	if err := s.MergeUsers(ctx, MergeParams{From: from.UserID, Into: into, Sub: from.Sub, CodeHash: hash, Now: now}); err != nil {
		t.Fatalf("merge: %v", err)
	}
	got, err := s.FeedbackByID(ctx, moved.ID)
	if err != nil || got.UserID != into || got.ClientID != "same-moved" {
		t.Fatalf("moved report %+v %v", got, err)
	}
	if got, err := s.FeedbackByID(ctx, other.ID); err != nil || got.StatusBy != into {
		t.Fatalf("the administrator's mark follows the merge %+v %v", got, err)
	}
}
