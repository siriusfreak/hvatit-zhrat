package domain

import (
	"strings"
	"time"
)

// Confidence is how sure the agent is about a meal estimate.
type Confidence string

const (
	ConfidenceHigh   Confidence = "high"
	ConfidenceMedium Confidence = "medium"
	ConfidenceLow    Confidence = "low"
)

// Confidences lists the values in the order the model is offered them.
var Confidences = []Confidence{ConfidenceHigh, ConfidenceMedium, ConfidenceLow}

// ParseConfidence reads a confidence as a model writes it: any case, stray
// spaces, the Russian words of the scale. Anything else is "" (unknown), so
// the caller decides the default instead of storing a value nobody maps.
func ParseConfidence(s string) Confidence {
	switch strings.ToLower(strings.TrimSpace(s)) {
	case "high", "высокая", "уверенно":
		return ConfidenceHigh
	case "medium", "med", "средняя", "примерно":
		return ConfidenceMedium
	case "low", "низкая", "наугад":
		return ConfidenceLow
	}
	return ""
}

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
	// Key is the item's stable id inside a draft's proposal ("i1", "i2", …; EnsureItemKeys, ADR-0004): patches
	// name items by it. It rides along into a saved meal's items JSON, where nothing reads it.
	Key string `json:"key,omitempty"`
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
	// NextKey (a draft's proposal only, ADR-0004) is the number of the next new item key: ApplyPatch keeps it
	// past every key the proposal ever had, so the key of a removed item is never given to a new one (a stored
	// chip patch naming it must not hit the newcomer). 0 = one past the largest key there is.
	NextKey int `json:",omitempty"`
	// Water (a draft's proposal only, ADR-0005) is where WaterML came from when it is from one of the person's
	// containers, or when water is all the draft is; WaterML stays the amount (always equal). nil = a meal's
	// tea or soup the old way.
	Water *MealWater `json:",omitempty"`
}

// MealWater is the water of a proposal from one of the person's containers (ADR-0005).
type MealWater struct {
	ContainerID int64   `json:"container_id,omitempty"` // 0 = water without a known container
	Name        string  `json:"name,omitempty"`         // the container's name when proposed (the view shows the current one)
	Fraction    float64 `json:"fraction,omitempty"`     // 1 = full, 0.5 = half; 0 = the ml were given directly
	// WaterOnly: nothing eaten. The proposal is one zero-kcal item «Вода · <name>» of WaterML grams, and
	// confirming it writes only a water entry.
	WaterOnly bool `json:"water_only,omitempty"`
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
