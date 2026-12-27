package postgres

import (
	"context"
	"testing"
)

func TestAnnouncements(t *testing.T) {
	s, ctx := testStore(t)
	var ids []int64
	for _, text := range []string{"Первое", "Второе\nс переносом", "Третье"} {
		a, err := s.InsertAnnouncement(ctx, text, 100200300)
		if err != nil {
			t.Fatal(err)
		}
		if a.ID == 0 || a.CreatedAt.IsZero() || a.Text != text {
			t.Fatalf("inserted %+v", a)
		}
		ids = append(ids, a.ID)
	}
	t.Cleanup(func() {
		_, _ = s.pool.Exec(context.Background(), `DELETE FROM announcements WHERE id = ANY($1)`, ids)
	})
	// No author (system message) is stored as NULL and read back as 0.
	sys, err := s.InsertAnnouncement(ctx, "Системное", 0)
	if err != nil {
		t.Fatal(err)
	}
	ids = append(ids, sys.ID)

	got, err := s.ListAnnouncements(ctx, ids[0], 10)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 3 || got[0].ID != sys.ID || got[0].CreatedBy != 0 || got[1].Text != "Третье" || got[2].Text != "Второе\nс переносом" {
		t.Fatalf("after the first, newest first: %+v", got)
	}
	if got[1].CreatedBy != 100200300 {
		t.Fatalf("author %d", got[1].CreatedBy)
	}
	if got, _ := s.ListAnnouncements(ctx, sys.ID, 10); len(got) != 0 {
		t.Fatalf("nothing newer than the newest: %+v", got)
	}
	if got, _ := s.ListAnnouncements(ctx, ids[0], 1); len(got) != 1 || got[0].ID != sys.ID {
		t.Fatalf("limit: %+v", got)
	}
}
