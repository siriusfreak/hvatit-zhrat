package agent_test

import (
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/llm/claude"
	"github.com/siriusfreak/hvatit-zhrat/internal/nutrition/openfoodfacts"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// liveRun is one line of the report.
type liveRun struct {
	Case        string
	Seconds     float64
	Error       string   `json:",omitempty"`
	NotFood     string   `json:",omitempty"`
	Kcal        float64  `json:",omitempty"`
	Description string   `json:",omitempty"`
	Items       []string `json:",omitempty"`
	Refinements []string `json:",omitempty"`
	Patches     int      `json:",omitempty"` // refinements with a ready correction
	Question    string   `json:",omitempty"`
	WaterML     int      `json:",omitempty"`
	Receipt     bool     `json:",omitempty"`
	Response    string   `json:",omitempty"`
	Usage       agent.Usage
}

// TestLivePhotos sends real photos through the agent as the app's drafts do, then corrects one in words. It
// costs model calls, so it runs by hand, before and after an upgrade of the agent library or of the model:
//
//	FOODBOT_LIVE=1 ANTHROPIC_API_KEY=… CLAUDE_MODEL=… CLAUDE_VISION_MODEL=… CLAUDE_EFFORT=low LIVE_PHOTOS=<dir of .jpg>
//	LIVE_OUT=<report.json> FOODBOT_TEST_DATABASE_URL=… go test ./internal/agent -run TestLivePhotos -timeout 20m
//
// A file named food_* must give a proposal with calories; other_* is only reported.
func TestLivePhotos(t *testing.T) {
	dir, dsn := os.Getenv("LIVE_PHOTOS"), os.Getenv("FOODBOT_TEST_DATABASE_URL")
	if os.Getenv("FOODBOT_LIVE") == "" || dir == "" || dsn == "" {
		t.Skip("FOODBOT_LIVE, LIVE_PHOTOS and FOODBOT_TEST_DATABASE_URL are not set")
	}
	ctx := context.Background()
	store, err := postgres.NewStore(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer store.Close()
	const user = -987654321
	if _, err := store.EnsureDevAccount(ctx, user); err != nil {
		t.Fatal(err)
	}
	log := slog.New(slog.NewTextHandler(io.Discard, nil))
	key, effort := os.Getenv("ANTHROPIC_API_KEY"), os.Getenv("CLAUDE_EFFORT")
	n := agent.New(claude.New(key, os.Getenv("CLAUDE_MODEL"), effort, log), claude.NewVision(key, os.Getenv("CLAUDE_VISION_MODEL"), effort, log),
		nil, store, openfoodfacts.New("hvatit-zhrat-live-test"), agent.NewSessionRegistry(), 16, log)

	var mu sync.Mutex
	var report []liveRun
	run := func(name string, in agent.ProcessInput) agent.ProcessResult {
		in.UserID, in.Now, in.Timezone, in.DraftOnly, in.Channel = user, time.Now(), "Europe/Berlin", true, agent.ChannelApp
		in.Containers = []postgres.Container{}
		cctx, cancel := context.WithTimeout(ctx, 4*time.Minute)
		defer cancel()
		start := time.Now()
		res, err := n.Process(cctx, in)
		r := liveRun{Case: name, Seconds: time.Since(start).Seconds(), Response: res.Response, Refinements: res.Refinements,
			Receipt: res.Receipt != nil, NotFood: res.NotFood, Usage: res.Usage}
		if err != nil {
			r.Error = err.Error()
		}
		if res.Question != nil {
			r.Question = res.Question.Text
		}
		if p := res.Proposed; p != nil {
			r.Kcal, r.Description, r.WaterML = p.TotalKcal, p.Description, p.WaterML
			for _, it := range p.Items {
				r.Items = append(r.Items, it.Name)
			}
		}
		for _, p := range res.RefinementPatches {
			if len(p.Ops) > 0 {
				r.Patches++
			}
		}
		mu.Lock()
		report = append(report, r)
		mu.Unlock()
		return res
	}
	photo := func(path string) domain.ImageBlob {
		b, err := os.ReadFile(path)
		if err != nil {
			t.Fatal(err)
		}
		return domain.ImageBlob{MimeType: "image/jpeg", Data: b}
	}
	files, _ := filepath.Glob(filepath.Join(dir, "*.jpg"))
	if len(files) == 0 {
		t.Fatal("no photos")
	}
	slots := make(chan struct{}, 4)
	var wg sync.WaitGroup
	do := func(f func()) {
		wg.Add(1)
		go func() {
			defer wg.Done()
			slots <- struct{}{}
			defer func() { <-slots }()
			f()
		}()
	}
	for _, f := range files {
		name := strings.TrimSuffix(filepath.Base(f), ".jpg")
		do(func() {
			taken := time.Now().Add(-time.Hour)
			res := run(name, agent.ProcessInput{Images: []domain.ImageBlob{photo(f)}, ImageKeys: []string{"live/" + name}, Unattended: true,
				PhotoTimes: []time.Time{taken}, DefaultEatenAt: taken})
			if strings.HasPrefix(name, "food_") && (res.Proposed == nil || res.Proposed.TotalKcal <= 0) {
				t.Errorf("%s: no proposal", name)
			}
			if name == "food_dl-borscht" && res.Proposed != nil {
				// The same draft corrected in words: the turn has the draft and no photo.
				fix := run(name+" + «съел половину, и ещё кусок хлеба»", agent.ProcessInput{Draft: res.Proposed, Caption: "съел половину, и ещё кусок чёрного хлеба"})
				if fix.Proposed == nil {
					t.Error("the correction in words gave no proposal")
				}
			}
		})
	}
	do(func() {
		if res := run("text", agent.ProcessInput{Caption: "два варёных яйца и полтарелки гречки, стакан воды"}); res.Proposed == nil {
			t.Error("text: no proposal")
		}
	})
	wg.Wait()
	b, _ := json.MarshalIndent(report, "", " ")
	if out := os.Getenv("LIVE_OUT"); out != "" {
		if err := os.WriteFile(out, b, 0o600); err != nil {
			t.Fatal(err)
		}
	}
	t.Logf("%s", b)
}
