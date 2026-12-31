package rpc

import (
	"context"
	"testing"
	"time"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/diary"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// The draft's and the meal's confidence reach the app as they are; nothing
// on the way turns them into medium.
func TestConfidenceReachesTheApp(t *testing.T) {
	cases := map[domain.Confidence]hzv1.Confidence{
		domain.ConfidenceHigh:   hzv1.Confidence_CONFIDENCE_HIGH,
		domain.ConfidenceMedium: hzv1.Confidence_CONFIDENCE_MEDIUM,
		domain.ConfidenceLow:    hzv1.Confidence_CONFIDENCE_LOW,
		"":                      hzv1.Confidence_CONFIDENCE_UNSPECIFIED,
	}
	for c, want := range cases {
		m := domain.MealEntry{ID: 3, Description: "Творог", Confidence: c, EatenAt: time.Now(),
			Items: []domain.MealItem{{Name: "Творог", Grams: 200, Kcal: 242}}}
		v := diary.View{Draft: postgres.Draft{ID: 9, Status: postgres.DraftReady, Entry: &m, Confident: c == domain.ConfidenceHigh}}
		d := draftToProto(context.Background(), v, time.UTC)
		if d.GetProposal().GetConfidence() != want || d.GetConfident() != (c == domain.ConfidenceHigh) {
			t.Errorf("%q: draft proposal %v confident=%v, want %v", c, d.GetProposal().GetConfidence(), d.GetConfident(), want)
		}
		if got := MealToProto(m, time.UTC, nil).GetConfidence(); got != want {
			t.Errorf("%q: meal %v, want %v", c, got, want)
		}
	}
}
