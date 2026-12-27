package domain

import "time"

// ReceiptSource says how a receipt reached us.
type ReceiptSource string

const (
	ReceiptSourcePhoto ReceiptSource = "photo" // фото/скрин чека, прочитан vision-моделью
	ReceiptSourcePDF   ReceiptSource = "pdf"   // электронный чек, прочитан текстовым слоем
	ReceiptSourceText  ReceiptSource = "text"  // пользователь перечислил покупки текстом
)

// Receipt is one store purchase — a shopping event, NOT food eaten. Its rows
// live in their own tables and never touch the calorie diary: they are the
// evidence the agent consults when the user later says something vague
// ("два кусочка хлеба") and we want to know WHICH bread that is.
type Receipt struct {
	ID          int64
	TGUserID    int64
	PurchasedAt time.Time
	Store       string
	Total       float64
	Currency    string
	Source      ReceiptSource
	ImageKeys   []string // MinIO keys of the receipt photos (empty for PDF/text)
	RawText     string   // vision transcript or PDF text layer — audit + re-parse
	TGMessageID int64
	Items       []ReceiptItem
	CreatedAt   time.Time
}

// ReceiptItem is one line of a receipt.
//
// RawName is kept exactly as printed ("ХЛЕБ ЦЕЛЬНОЗЕРН.ХАР.400Г") because
// that is what a search has to match against; Name is the model's readable
// rendering of it. Quantity/Unit/PackG are best-effort: a receipt line often
// carries no weight at all.
type ReceiptItem struct {
	ID          int64
	ReceiptID   int64
	LineNo      int
	RawName     string
	Name        string
	Brand       string
	Category    string // свободная категория от модели: «хлеб», «молочное», …
	Quantity    float64
	Unit        string  // «шт» | «кг» | «г» | «л» | «мл» | «уп»
	PackG       float64 // масса/объём одной упаковки, если читается из названия
	Price       float64
	NotFood     bool // пакет, бытовая химия и прочее несъедобное
	PurchasedAt time.Time
	Store       string

	// Enrichment: КБЖУ на 100 г, подтянутые сразу после сохранения чека —
	// чтобы к моменту «съел кусок хлеба» цифры уже лежали рядом с покупкой.
	// EnrichSource пуст, пока обогащение не отработало.
	Kcal100g     float64
	Protein100g  float64
	Fat100g      float64
	Carbs100g    float64
	Fiber100g    float64
	OFFCode      string // штрихкод найденного продукта в Open Food Facts
	EnrichSource string // "user" (поправил сам) | "openfoodfacts" | "similar" (аналоги) | "web" | "model" | "" (не найдено)
	SourceURL    string // страница, откуда взяты цифры (для "web")
}

// Enriched reports whether the line carries usable nutrition figures.
func (it ReceiptItem) Enriched() bool { return it.EnrichSource != "" && it.Kcal100g > 0 }

// Verified reports whether the figures come from a real product record
// rather than a textbook estimate — the only ones worth reusing.
func (it ReceiptItem) Verified() bool {
	return it.Enriched() && (it.EnrichSource == SourceUser || it.EnrichSource == "openfoodfacts" ||
		it.EnrichSource == "web" || it.EnrichSource == "similar")
}

// SourceUser marks figures the user set by hand. They outrank every lookup:
// enrichment never touches such a line again, and the next receipt with the
// same printed name takes them as known.
const SourceUser = "user"
