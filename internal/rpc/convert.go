package rpc

import (
	"strings"
	"time"

	"google.golang.org/protobuf/types/known/timestamppb"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// Shared conversions between the domain types and the API. Every service uses these, so the app sees one
// shape for a meal or a receipt wherever it comes from.

// Ts converts an instant; the zero time becomes nil (field unset).
func Ts(t time.Time) *timestamppb.Timestamp {
	if t.IsZero() {
		return nil
	}
	return timestamppb.New(t)
}

// TimeOf converts a protobuf timestamp; nil becomes the zero time.
func TimeOf(ts *timestamppb.Timestamp) time.Time {
	if ts == nil {
		return time.Time{}
	}
	return ts.AsTime()
}

// LocalDateOf is the calendar day of t in loc.
func LocalDateOf(t time.Time, loc *time.Location) *hzv1.LocalDate {
	t = t.In(loc)
	return &hzv1.LocalDate{Year: int32(t.Year()), Month: int32(t.Month()), Day: int32(t.Day())}
}

// DayStart is local midnight of d in loc; ok is false for a nil or impossible date.
func DayStart(d *hzv1.LocalDate, loc *time.Location) (time.Time, bool) {
	if d == nil || d.Month < 1 || d.Month > 12 || d.Day < 1 || d.Day > 31 || d.Year < 2000 || d.Year > 2200 {
		return time.Time{}, false
	}
	t := time.Date(int(d.Year), time.Month(d.Month), int(d.Day), 0, 0, 0, 0, loc)
	if t.Day() != int(d.Day) { // 31 February rolled over
		return time.Time{}, false
	}
	return t, true
}

// DaysAgo turns a local date into the store's "days ago" offset relative to today in loc
// (0 = today, 1 = yesterday, -1 = tomorrow).
func DaysAgo(d *hzv1.LocalDate, now time.Time, loc *time.Location) (int, bool) {
	day, ok := DayStart(d, loc)
	if !ok {
		return 0, false
	}
	n := now.In(loc)
	today := time.Date(n.Year(), n.Month(), n.Day(), 0, 0, 0, 0, loc)
	// Round through hours: DST days are 23 or 25 hours long.
	return int((today.Sub(day).Hours() + 12) / 24), true
}

// LoadLocation returns the user's zone or UTC when the name is empty or unknown.
func LoadLocation(tz string) *time.Location {
	if tz == "" {
		return time.UTC
	}
	loc, err := time.LoadLocation(tz)
	if err != nil {
		return time.UTC
	}
	return loc
}

func MacrosOf(kcal, protein, fat, carbs, fiber float64) *hzv1.Macros {
	return &hzv1.Macros{Kcal: kcal, ProteinG: protein, FatG: fat, CarbsG: carbs, FiberG: fiber}
}

func ConfidenceToProto(c domain.Confidence) hzv1.Confidence {
	switch c {
	case domain.ConfidenceHigh:
		return hzv1.Confidence_CONFIDENCE_HIGH
	case domain.ConfidenceLow:
		return hzv1.Confidence_CONFIDENCE_LOW
	case domain.ConfidenceMedium:
		return hzv1.Confidence_CONFIDENCE_MEDIUM
	}
	return hzv1.Confidence_CONFIDENCE_UNSPECIFIED
}

func MealSourceToProto(s domain.Source) hzv1.MealSource {
	switch s {
	case domain.SourcePhoto:
		return hzv1.MealSource_MEAL_SOURCE_PHOTO
	case domain.SourceText:
		return hzv1.MealSource_MEAL_SOURCE_TEXT
	case domain.SourceBarcode:
		return hzv1.MealSource_MEAL_SOURCE_BARCODE
	}
	return hzv1.MealSource_MEAL_SOURCE_UNSPECIFIED
}

func ItemSourceToProto(s domain.ItemSource) hzv1.ItemSource {
	switch s {
	case domain.ItemSourceModel:
		return hzv1.ItemSource_ITEM_SOURCE_MODEL
	case domain.ItemSourceOpenFood:
		return hzv1.ItemSource_ITEM_SOURCE_OPENFOODFACTS
	case domain.ItemSourceUser:
		return hzv1.ItemSource_ITEM_SOURCE_USER
	}
	return hzv1.ItemSource_ITEM_SOURCE_UNSPECIFIED
}

func ItemSourceFromProto(s hzv1.ItemSource) domain.ItemSource {
	switch s {
	case hzv1.ItemSource_ITEM_SOURCE_OPENFOODFACTS:
		return domain.ItemSourceOpenFood
	case hzv1.ItemSource_ITEM_SOURCE_MODEL:
		return domain.ItemSourceModel
	}
	return domain.ItemSourceUser
}

func MealItemToProto(it domain.MealItem) *hzv1.MealItem {
	return &hzv1.MealItem{
		Name:   it.Name,
		Grams:  it.Grams,
		Macros: MacrosOf(it.Kcal, it.ProteinG, it.FatG, it.CarbsG, it.FiberG),
		Source: ItemSourceToProto(it.Source),
		Key:    it.Key,
	}
}

func MealItemFromProto(it *hzv1.MealItem) domain.MealItem {
	m := it.GetMacros()
	return domain.MealItem{
		Name:     strings.TrimSpace(it.GetName()),
		Grams:    it.GetGrams(),
		Kcal:     m.GetKcal(),
		ProteinG: m.GetProteinG(),
		FatG:     m.GetFatG(),
		CarbsG:   m.GetCarbsG(),
		FiberG:   m.GetFiberG(),
		Source:   ItemSourceFromProto(it.GetSource()),
	}
}

// MealTypeFor derives the meal type from the local hour: 05-11 breakfast, 11-16 lunch, 16-22 dinner,
// otherwise a snack.
func MealTypeFor(t time.Time, loc *time.Location) hzv1.MealType {
	h := t.In(loc).Hour()
	switch {
	case h >= 5 && h < 11:
		return hzv1.MealType_MEAL_TYPE_BREAKFAST
	case h >= 11 && h < 16:
		return hzv1.MealType_MEAL_TYPE_LUNCH
	case h >= 16 && h < 22:
		return hzv1.MealType_MEAL_TYPE_DINNER
	}
	return hzv1.MealType_MEAL_TYPE_SNACK
}

// PhotosOf turns stored object keys into API photos; times holds capture times by key when known.
func PhotosOf(keys []string, times map[string]time.Time) []*hzv1.Photo {
	out := make([]*hzv1.Photo, 0, len(keys))
	for _, k := range keys {
		p := &hzv1.Photo{Key: k}
		if t, ok := times[k]; ok {
			p.TakenAt = Ts(t)
		}
		out = append(out, p)
	}
	return out
}

// MealToProto converts a saved meal (or a draft's proposal, ID 0).
func MealToProto(m domain.MealEntry, loc *time.Location, photoTimes map[string]time.Time) *hzv1.Meal {
	items := make([]*hzv1.MealItem, 0, len(m.Items))
	for _, it := range m.Items {
		items = append(items, MealItemToProto(it))
	}
	return &hzv1.Meal{
		Id:          m.ID,
		EatenAt:     Ts(m.EatenAt),
		Description: m.Description,
		Totals:      MacrosOf(m.TotalKcal, m.TotalProteinG, m.TotalFatG, m.TotalCarbsG, m.TotalFiberG),
		Items:       items,
		Confidence:  ConfidenceToProto(m.Confidence),
		Source:      MealSourceToProto(m.Source),
		Photos:      PhotosOf(m.ImageKeys, photoTimes),
		WaterMl:     int32(m.WaterML),
		MealType:    MealTypeFor(m.EatenAt, loc),
		ChangeSeq:   m.ChangeSeq,
		UpdatedAt:   Ts(m.UpdatedAt),
	}
}

func ReceiptSourceToProto(s domain.ReceiptSource) hzv1.ReceiptSource {
	switch s {
	case domain.ReceiptSourcePhoto:
		return hzv1.ReceiptSource_RECEIPT_SOURCE_PHOTO
	case domain.ReceiptSourcePDF:
		return hzv1.ReceiptSource_RECEIPT_SOURCE_PDF
	case domain.ReceiptSourceText:
		return hzv1.ReceiptSource_RECEIPT_SOURCE_TEXT
	}
	return hzv1.ReceiptSource_RECEIPT_SOURCE_UNSPECIFIED
}

func ReceiptItemToProto(it domain.ReceiptItem) *hzv1.ReceiptItem {
	return &hzv1.ReceiptItem{
		LineNo:       int32(it.LineNo),
		RawName:      it.RawName,
		Name:         it.Name,
		Brand:        it.Brand,
		Category:     it.Category,
		Quantity:     it.Quantity,
		Unit:         it.Unit,
		PackG:        it.PackG,
		Price:        it.Price,
		NotFood:      it.NotFood,
		Per_100G:     MacrosOf(it.Kcal100g, it.Protein100g, it.Fat100g, it.Carbs100g, it.Fiber100g),
		EnrichSource: it.EnrichSource,
		SourceUrl:    it.SourceURL,
	}
}

func ReceiptToProto(r domain.Receipt) *hzv1.Receipt {
	items := make([]*hzv1.ReceiptItem, 0, len(r.Items))
	var edible, enriched int32
	for _, it := range r.Items {
		items = append(items, ReceiptItemToProto(it))
		if !it.NotFood {
			edible++
			if it.Enriched() {
				enriched++
			}
		}
	}
	return &hzv1.Receipt{
		Id:            r.ID,
		PurchasedAt:   Ts(r.PurchasedAt),
		Store:         r.Store,
		Total:         r.Total,
		Currency:      r.Currency,
		Source:        ReceiptSourceToProto(r.Source),
		Photos:        PhotosOf(r.ImageKeys, nil),
		Items:         items,
		EdibleCount:   edible,
		EnrichedCount: enriched,
	}
}

func AccessToProto(a domain.Access) hzv1.Access {
	switch a {
	case domain.AccessApproved:
		return hzv1.Access_ACCESS_APPROVED
	case domain.AccessBlocked:
		return hzv1.Access_ACCESS_BLOCKED
	case domain.AccessPending:
		return hzv1.Access_ACCESS_PENDING
	}
	return hzv1.Access_ACCESS_UNSPECIFIED
}

func AccessFromProto(a hzv1.Access) (domain.Access, bool) {
	switch a {
	case hzv1.Access_ACCESS_APPROVED:
		return domain.AccessApproved, true
	case hzv1.Access_ACCESS_BLOCKED:
		return domain.AccessBlocked, true
	case hzv1.Access_ACCESS_PENDING:
		return domain.AccessPending, true
	}
	return "", false
}
