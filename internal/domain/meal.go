package domain

import "time"

// Confidence is how sure the agent is about a meal estimate.
type Confidence string

const (
	ConfidenceHigh   Confidence = "high"
	ConfidenceMedium Confidence = "medium"
	ConfidenceLow    Confidence = "low"
)

// Source describes how a meal entry was produced.
type Source string

const (
	SourcePhoto   Source = "photo"
	SourceText    Source = "text"
	SourceBarcode Source = "barcode"
)

// ItemSource tells where one MealItem's nutrition numbers came from.
type ItemSource string

const (
	ItemSourceModel    ItemSource = "model"         // LLM guess
	ItemSourceOpenFood ItemSource = "openfoodfacts" // OFF lookup
	ItemSourceUser     ItemSource = "user"          // user-provided override
)

// MealItem is one component of a meal (e.g. "oatmeal", 80 g, 296 kcal, …).
// Stored as JSONB inside MealEntry.Items.
type MealItem struct {
	Name     string     `json:"name"`
	Grams    float64    `json:"grams"`
	Kcal     float64    `json:"kcal"`
	ProteinG float64    `json:"protein_g"`
	FatG     float64    `json:"fat_g"`
	CarbsG   float64    `json:"carbs_g"`
	FiberG   float64    `json:"fiber_g"` // dietary fibre; 0 for older rows
	Source   ItemSource `json:"source"`
}

// MealEntry is one logged meal — what the user ate at a given moment.
type MealEntry struct {
	ID            int64
	TGUserID      int64
	EatenAt       time.Time
	Description   string
	TotalKcal     float64
	TotalProteinG float64
	TotalFatG     float64
	TotalCarbsG   float64
	TotalFiberG   float64
	Confidence    Confidence
	Source        Source
	Items         []MealItem
	ImageKeys     []string // MinIO object keys for photos that belong to this meal
	RawAgentJSON  []byte
	TGMessageID   int64 // user's last message id (for reply ack)
	BotMessageID  int64 // last bot reply id for this meal (for edit-by-reply routing)
	// WaterML is the meal's hydration contribution (drinks 1:1, soups ~80%,
	// solid food 0). Not a meal_entries column — on save it becomes a
	// water_entries row linked via meal_id (deleted with the meal).
	WaterML   int
	CreatedAt time.Time
	// ChangeSeq and UpdatedAt are set by triggers on every write (the Health sync version, see
	// store/postgres/schema_app.go). Zero when the query did not select them.
	ChangeSeq int64
	UpdatedAt time.Time
}

// SumTotals fills the Total* fields from Items. Use when the agent only gives
// per-item numbers and we want a single source of truth for the totals.
func (m *MealEntry) SumTotals() {
	var k, p, f, c, fi float64
	for _, it := range m.Items {
		k += it.Kcal
		p += it.ProteinG
		f += it.FatG
		c += it.CarbsG
		fi += it.FiberG
	}
	m.TotalKcal = k
	m.TotalProteinG = p
	m.TotalFatG = f
	m.TotalCarbsG = c
	m.TotalFiberG = fi
}

// DaySummary is the aggregate over a single day.
type DaySummary struct {
	Day           time.Time
	Entries       int
	TotalKcal     float64
	TotalProteinG float64
	TotalFatG     float64
	TotalCarbsG   float64
	TotalFiberG   float64
}
