// Package diary turns photos, text and voice into DRAFT meals with the agent, persisted in meal_drafts, and
// confirms them into the diary (docs/app/ADR-0001-app.md, "Черновик: один ход").
//
// A draft is a row, not a chat: every correction (an amendment, an answer, a refinement, more photos) is a
// new input on the row and a fresh, stateless agent run over the whole draft — its previous proposal, the
// stored description of photos already seen, all its photo keys. Workers claim queued drafts one per person
// at a time; every change is published with NOTIFY hz_drafts and fanned out to Watch subscribers. The
// person confirms a draft by its version, so what is saved is exactly what they saw.
package diary

import (
	"context"
	"errors"
	"log/slog"
	"os"
	"sync"
	"sync/atomic"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/photos"
	"github.com/siriusfreak/hvatit-zhrat/internal/speech/whisper"
	"github.com/siriusfreak/hvatit-zhrat/internal/storage/objects"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

type Options struct {
	Workers          int           // DRAFT_WORKERS, default 2
	TurnTimeout      time.Duration // default 10 min
	MaxPhotos        int           // default 10
	AutoDraftsPerDay int           // AUTO_DRAFTS_PER_DAY, default 40
	FakeAgent        bool          // HZ_FAKE_AGENT=1: deterministic drafts, no LLM
	DatabaseURL      string        // for LISTEN/NOTIFY on a dedicated connection

	// DraftsPerDay bounds the drafts of one person in 24 hours, all origins together (each is an AI run):
	// default 300. QueuedPerUser bounds the drafts of one person waiting for the AI or in its hands:
	// default 50 (a day of the app's own finds fits).
	DraftsPerDay  int
	QueuedPerUser int

	// The rest have defaults; tests shorten them.
	StaleAfter    time.Duration // a processing draft older than this lost its worker: default 15 min
	MaxAttempts   int           // runs before a draft that keeps losing its worker fails: default 3
	MaintainEvery time.Duration // stale reclaim and auto-confirm: default 1 min
	PollEvery     time.Duration // idle workers look for work at least this often: default 5 s
	// VoiceAtOnce bounds the recordings transcribed at once (the whisper GPU is the cluster's, and each
	// call holds its recording, up to 20 MiB, for minutes): default 2. One person has one at a time.
	VoiceAtOnce int
	// Objects replaces objs as the photo storage (local runs without MinIO, tests).
	Objects photos.Objects
	// AIProvider is who recognises photos and texts on this server (GetServerInfo.ai_provider): a consent
	// given for another provider does not let a run send anything (postgres.ConsentCovers). "" = not compared.
	AIProvider string
}

// consents reports whether the owner's AI consent covers the provider this service runs on: their photos and
// words may go to the AI.
func (s *Service) consents(owner postgres.DraftOwner) bool {
	return owner.Consent && postgres.ConsentCovers(owner.ConsentProvider, s.opts.AIProvider)
}

func (o Options) withDefaults() Options {
	if o.Workers <= 0 {
		o.Workers = 2
	}
	if o.TurnTimeout <= 0 {
		o.TurnTimeout = 10 * time.Minute
	}
	if o.MaxPhotos <= 0 {
		o.MaxPhotos = 10
	}
	if o.AutoDraftsPerDay <= 0 {
		o.AutoDraftsPerDay = 40
	}
	if o.DraftsPerDay <= 0 {
		o.DraftsPerDay = 300
	}
	if o.QueuedPerUser <= 0 {
		o.QueuedPerUser = 50
	}
	if o.StaleAfter <= 0 {
		o.StaleAfter = 15 * time.Minute
	}
	if o.MaxAttempts <= 0 {
		o.MaxAttempts = 3
	}
	if o.MaintainEvery <= 0 {
		o.MaintainEvery = time.Minute
	}
	if o.PollEvery <= 0 {
		o.PollEvery = 5 * time.Second
	}
	if o.VoiceAtOnce <= 0 {
		o.VoiceAtOnce = 2
	}
	return o
}

// turnRunner is the agent as the workers use it: *agent.Nutritionist, the
// fake agent, or a test double.
type turnRunner interface {
	Process(ctx context.Context, in agent.ProcessInput) (agent.ProcessResult, error)
	EndSession(ctx context.Context, userID int64, sessionID string) error
}

type enricher interface {
	EnrichReceipt(ctx context.Context, receiptID, userID int64) (agent.EnrichResult, error)
}

type transcriber interface {
	Transcribe(ctx context.Context, data []byte, filename string) (string, error)
}

type Service struct {
	store *postgres.Store
	objs  *objects.Client
	ag    *agent.Nutritionist
	stt   *whisper.Client
	opts  Options
	log   *slog.Logger

	photos      *photos.Service
	runner      turnRunner // nil = no AI configured (and not fake)
	testRunner  turnRunner // set by tests: replaces runner and the fake
	enricher    enricher   // nil = receipts are not enriched
	transcriber transcriber
	hub         *hub
	wake        chan struct{}
	now         func() time.Time
	host        string

	// base is the context of Run: background work (receipt enrichment)
	// outlives a turn but not the service.
	base      context.Context
	running   atomic.Bool
	bg        sync.WaitGroup
	enrichSem chan struct{}

	listening   atomic.Bool // the LISTEN connection is up: changes arrive through NOTIFY
	listenOnce  sync.Once
	listenReady chan struct{}

	// Turns of transcription: voiceTurns at once in all, one per person (voiceUsers).
	voiceTurns chan struct{}
	voiceMu    sync.Mutex
	voiceUsers map[int64]*userTurn
}

// userTurn is one person's single turn, kept while someone waits for it.
type userTurn struct {
	ch   chan struct{}
	refs int
}

func New(store *postgres.Store, objs *objects.Client, ag *agent.Nutritionist, stt *whisper.Client, opts Options, log *slog.Logger) *Service {
	opts = opts.withDefaults()
	if log == nil {
		log = slog.Default()
	}
	var storage photos.Objects
	if objs != nil {
		storage = objs
	}
	if opts.Objects != nil {
		storage = opts.Objects
	}
	host, _ := os.Hostname()
	if host == "" {
		host = "diary"
	}
	s := &Service{
		store:       store,
		objs:        objs,
		ag:          ag,
		stt:         stt,
		opts:        opts,
		log:         log,
		photos:      photos.New(store, storage, log),
		hub:         newHub(),
		wake:        make(chan struct{}, opts.Workers),
		now:         time.Now,
		host:        host,
		base:        context.Background(),
		enrichSem:   make(chan struct{}, 2),
		listenReady: make(chan struct{}),
		voiceTurns:  make(chan struct{}, opts.VoiceAtOnce),
		voiceUsers:  map[int64]*userTurn{},
	}
	if ag != nil {
		s.runner = ag
		s.enricher = ag
	}
	if stt != nil {
		s.transcriber = stt
	}
	return s
}

// Run starts the workers, the auto-confirm loop and the NOTIFY listener; returns when ctx ends.
func (s *Service) Run(ctx context.Context) error {
	if !s.running.CompareAndSwap(false, true) {
		return errors.New("diary: Run called twice")
	}
	s.base = ctx
	s.log.Info("drafts running", "workers", s.opts.Workers, "fake_agent", s.opts.FakeAgent,
		"ai", s.runner != nil || s.opts.FakeAgent, "voice", s.transcriber != nil, "listen", s.opts.DatabaseURL != "",
		"storage", s.photos.Available())
	var wg sync.WaitGroup
	if s.opts.DatabaseURL != "" {
		wg.Add(1)
		go func() { defer wg.Done(); s.listen(ctx) }()
	}
	wg.Add(1)
	go func() { defer wg.Done(); s.maintain(ctx) }()
	for i := 0; i < s.opts.Workers; i++ {
		wg.Add(1)
		go func(n int) { defer wg.Done(); s.worker(ctx, n) }(i)
	}
	<-ctx.Done()
	wg.Wait()
	s.bg.Wait()
	s.log.Info("drafts stopped")
	return nil
}

// VoiceEnabled reports whether SubmitVoice and Transcribe can work.
func (s *Service) VoiceEnabled() bool { return s.transcriber != nil }

// UploadPhoto validates and stores one photo of the user (photos.Service.Upload).
func (s *Service) UploadPhoto(ctx context.Context, userID int64, in photos.UploadInput) (photos.Photo, bool, error) {
	return s.photos.Upload(ctx, userID, in)
}

// GetPhoto serves one of the user's photos scaled to maxEdge (photos.Service.Get).
func (s *Service) GetPhoto(ctx context.Context, userID int64, key string, maxEdge int) (photos.Image, error) {
	return s.photos.Get(ctx, userID, key, maxEdge)
}

// GetPhotoPart is GetPhoto of a part of the photo (a container's thumbnail, ADR-0005).
func (s *Service) GetPhotoPart(ctx context.Context, userID int64, key string, maxEdge int, crop photos.Crop) (photos.Image, error) {
	return s.photos.GetPart(ctx, userID, key, maxEdge, crop)
}

// kick wakes an idle worker: a draft was queued.
func (s *Service) kick() {
	select {
	case s.wake <- struct{}{}:
	default:
	}
}

// runnerFor picks the agent of a turn.
func (s *Service) runnerFor(d postgres.Draft) turnRunner {
	switch {
	case s.testRunner != nil:
		return s.testRunner
	case s.opts.FakeAgent:
		return fakeAgent{hint: d.Hint}
	}
	return s.runner
}
