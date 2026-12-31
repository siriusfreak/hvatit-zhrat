package domain

import (
	"math"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"
)

// Instant edits of a draft's proposal (docs/app/ADR-0004-instant-edits.md): a Patch is an ordered list of
// operations on the proposal's items, addressed by MealItem.Key. The AI computes one for every refinement
// chip and answer option together with the proposal; the app makes them for edits by hand. ApplyPatch is
// the one engine both use; the app runs the same algorithm (app/crates/hz-core/src/patch.rs) and both are
// tested against internal/domain/testdata/patches.json.

// Patch operation names (PatchOp.Op).
const (
	OpSetGrams    = "set_grams"
	OpScale       = "scale"
	OpSetItem     = "set_item"
	OpRemove      = "remove"
	OpAdd         = "add"
	OpWater       = "water"
	OpEatenAt     = "eaten_at"
	OpDescription = "description"
	OpConfidence  = "confidence"
	// OpPour is water from a container (ADR-0005): WaterML (required here: a pour given by its fraction alone
	// is resolved into ml by the caller, who knows the containers' volumes), ContainerID, Fraction.
	OpPour = "pour"
)

// Bounds of a patch and of the items it writes (the same as DiaryService.UpdateMeal's).
const (
	MaxPatchItems     = 50
	MaxItemGrams      = 5000.0
	MaxItemKcal       = 10000.0
	MaxItemMacro      = 1000.0 // protein, fat, carbs
	MaxItemFiber      = 500.0
	MaxItemNameRunes  = 120
	MaxDescRunes      = 300
	MaxPatchWaterML   = 5000
	MinPourML         = 10 // AddWater's smallest amount
	MinPourFraction   = 0.05
	MaxPourFraction   = 5.0
	MinScaleFactor    = 0.1
	MaxScaleFactor    = 5.0
	MaxPatchOps       = 6 // a patch the model made (the app's may be longer)
	MaxPatchAddsModel = 3
)

// Patch is a correction of a draft's proposal.
type Patch struct {
	ID    string    `json:"id,omitempty"`    // "r0".."r2", "q0".."q3"; "" = made by the app, or no usable patch
	Label string    `json:"label,omitempty"` // the chip's text, in the person's language
	Ops   []PatchOp `json:"ops"`
}

// Usable reports whether the patch can be applied instantly: it has an id (a stored patch the model made and
// the server checked).
func (p Patch) Usable() bool { return p.ID != "" }

// PatchOp is one operation of a Patch; Op names which fields it reads.
type PatchOp struct {
	Op         string     `json:"op"`
	Key        string     `json:"key,omitempty"`  // set_grams, set_item, remove
	Keys       []string   `json:"keys,omitempty"` // scale: none = every item there is at this op
	Grams      float64    `json:"grams,omitempty"`
	Factor     float64    `json:"factor,omitempty"`
	Item       *MealItem  `json:"item,omitempty"` // set_item, add
	WaterML    int        `json:"water_ml,omitempty"`
	EatenAt    time.Time  `json:"eaten_at,omitzero"`
	Text       string     `json:"text,omitempty"` // description
	Confidence Confidence `json:"confidence,omitempty"`
	// pour (ADR-0005): the container (0 = none) and the share of it; the amount is WaterML, Text the
	// container's name when the server knows it.
	ContainerID int64   `json:"container_id,omitempty"`
	Fraction    float64 `json:"fraction,omitempty"`
}

// Codes of PatchError (for logs and the golden tests; the person sees a general text).
const (
	PatchUnknownKey   = "unknown_key"
	PatchNoMass       = "no_mass"
	PatchBounds       = "bounds"
	PatchLastItem     = "last_item"
	PatchTooManyItems = "too_many_items"
	PatchEmpty        = "empty"
)

// PatchError is why a patch does not fit a proposal.
type PatchError struct {
	Code string
	Op   int // index of the failing op (-1: the patch as a whole)
}

func (e *PatchError) Error() string {
	if e.Op < 0 {
		return "patch: " + e.Code
	}
	return "patch op " + strconv.Itoa(e.Op) + ": " + e.Code
}

func patchErr(code string, op int) error { return &PatchError{Code: code, Op: op} }

// Round1 rounds to one decimal, halves away from zero (Rust: (x * 10.0).round() / 10.0).
func Round1(x float64) float64 { return math.Round(x*10) / 10 }

// keyNumber is N of a key "i<N>" (0 for any other key).
func keyNumber(k string) int {
	if len(k) < 2 || k[0] != 'i' {
		return 0
	}
	n, err := strconv.Atoi(k[1:])
	if err != nil || n <= 0 || strconv.Itoa(n) != k[1:] {
		return 0
	}
	return n
}

// nextKeyNumber is the number of the next new key: one past the largest "i<N>" there is.
func nextKeyNumber(items []MealItem) int {
	n := 0
	for _, it := range items {
		n = max(n, keyNumber(it.Key))
	}
	return n + 1
}

// EnsureItemKeys gives every item without a key (or with one another item already has) the next free
// "i<N>", in order: a proposal without keys gets i1..iN, the same on every read. NextKey ends one past every
// key there is, and never below what it was (the high-water mark of the draft's keys).
func EnsureItemKeys(e *MealEntry) {
	seen := make(map[string]bool, len(e.Items))
	next := max(nextKeyNumber(e.Items), e.NextKey)
	for i := range e.Items {
		k := e.Items[i].Key
		if k == "" || seen[k] {
			k = "i" + strconv.Itoa(next)
			next++
			e.Items[i].Key = k
		}
		seen[k] = true
	}
	e.NextKey = next
}

// CheckItem reports whether an item a patch writes is within the bounds of a meal item: a name of 1..120
// runes, nothing negative or not a number, grams ≤ 5000, kcal ≤ 10000, macros ≤ 1000, fibre ≤ 500.
func CheckItem(it MealItem) bool {
	n := utf8.RuneCountInString(strings.TrimSpace(it.Name))
	if n == 0 || n > MaxItemNameRunes {
		return false
	}
	return numbersFit(it)
}

// numbersFit is the numeric half of CheckItem: what set_grams and scale must leave within bounds.
func numbersFit(it MealItem) bool {
	for _, v := range []float64{it.Grams, it.Kcal, it.ProteinG, it.FatG, it.CarbsG, it.FiberG} {
		if math.IsNaN(v) || math.IsInf(v, 0) || v < 0 {
			return false
		}
	}
	return it.Grams <= MaxItemGrams && it.Kcal <= MaxItemKcal && it.ProteinG <= MaxItemMacro &&
		it.FatG <= MaxItemMacro && it.CarbsG <= MaxItemMacro && it.FiberG <= MaxItemFiber
}

func scaleItem(it *MealItem, f float64) {
	it.Grams = Round1(it.Grams * f)
	it.Kcal = Round1(it.Kcal * f)
	it.ProteinG = Round1(it.ProteinG * f)
	it.FatG = Round1(it.FatG * f)
	it.CarbsG = Round1(it.CarbsG * f)
	it.FiberG = Round1(it.FiberG * f)
}

func badNumber(v float64) bool { return math.IsNaN(v) || math.IsInf(v, 0) }

// ApplyPatch runs the patch's operations in order on a copy of e and returns it with the totals summed
// from the items. A pure function: no clock, database or language. The error is a *PatchError.
func ApplyPatch(e MealEntry, p Patch) (MealEntry, error) {
	if len(p.Ops) == 0 {
		return e, patchErr(PatchEmpty, -1)
	}
	out := e
	out.Items = append([]MealItem(nil), e.Items...)
	out.ImageKeys = append([]string(nil), e.ImageKeys...)
	EnsureItemKeys(&out)
	find := func(key string) int {
		if key == "" {
			return -1
		}
		for i := range out.Items {
			if out.Items[i].Key == key {
				return i
			}
		}
		return -1
	}
	// A water-only proposal (ADR-0005) has one item, the water: an edit of its amount is an edit of the water,
	// and food added to it or written over it makes it a meal (waterEdit). waterKey is "" otherwise.
	waterKey, leftWater := "", false
	if out.Water != nil && out.Water.WaterOnly && len(out.Items) > 0 {
		waterKey = out.Items[0].Key
	}
	for n, op := range p.Ops {
		if waterKey != "" {
			done, err := waterEdit(&out, op, waterKey, n)
			if err != nil {
				return e, err
			}
			if done {
				continue
			}
			if out.Water == nil || !out.Water.WaterOnly {
				waterKey, leftWater = "", true
			}
		}
		switch op.Op {
		case OpSetGrams:
			i := find(op.Key)
			if i < 0 {
				return e, patchErr(PatchUnknownKey, n)
			}
			g := Round1(op.Grams)
			if badNumber(op.Grams) || g <= 0 || g > MaxItemGrams {
				return e, patchErr(PatchBounds, n)
			}
			it := &out.Items[i]
			if it.Grams <= 0 {
				return e, patchErr(PatchNoMass, n)
			}
			scaleItem(it, g/it.Grams)
			it.Grams = g
			it.Source = ItemSourceUser
			if !numbersFit(*it) {
				return e, patchErr(PatchBounds, n)
			}
		case OpScale:
			if badNumber(op.Factor) || op.Factor < MinScaleFactor || op.Factor > MaxScaleFactor {
				return e, patchErr(PatchBounds, n)
			}
			idx := make([]int, 0, len(out.Items))
			if len(op.Keys) == 0 {
				for i := range out.Items {
					idx = append(idx, i)
				}
			} else {
				seen := map[int]bool{}
				for _, k := range op.Keys {
					i := find(k)
					if i < 0 {
						return e, patchErr(PatchUnknownKey, n)
					}
					if !seen[i] {
						seen[i] = true
						idx = append(idx, i)
					}
				}
			}
			for _, i := range idx {
				scaleItem(&out.Items[i], op.Factor)
				if !numbersFit(out.Items[i]) {
					return e, patchErr(PatchBounds, n) // 2000 g × 5: past what set_grams and UpdateMeal allow
				}
			}
		case OpSetItem:
			i := find(op.Key)
			if i < 0 {
				return e, patchErr(PatchUnknownKey, n)
			}
			if op.Item == nil || !CheckItem(*op.Item) {
				return e, patchErr(PatchBounds, n)
			}
			it := *op.Item
			it.Name = strings.TrimSpace(it.Name)
			it.Key = out.Items[i].Key
			if it.Source == "" {
				it.Source = ItemSourceUser
			}
			out.Items[i] = it
		case OpRemove:
			i := find(op.Key)
			if i < 0 {
				return e, patchErr(PatchUnknownKey, n)
			}
			if len(out.Items) == 1 {
				return e, patchErr(PatchLastItem, n)
			}
			out.Items = append(out.Items[:i], out.Items[i+1:]...)
		case OpAdd:
			if op.Item == nil || !CheckItem(*op.Item) {
				return e, patchErr(PatchBounds, n)
			}
			if len(out.Items) >= MaxPatchItems {
				return e, patchErr(PatchTooManyItems, n)
			}
			it := *op.Item
			it.Name = strings.TrimSpace(it.Name)
			it.Key = "i" + strconv.Itoa(out.NextKey) // never a key the proposal had (EnsureItemKeys above)
			out.NextKey++
			if it.Source == "" {
				it.Source = ItemSourceUser
			}
			out.Items = append(out.Items, it)
		case OpWater:
			if op.WaterML < 0 || op.WaterML > MaxPatchWaterML {
				return e, patchErr(PatchBounds, n)
			}
			out.WaterML = op.WaterML
			if out.Water != nil {
				w := *out.Water
				w.Fraction = 0
				out.Water = &w
				if w.WaterOnly && op.WaterML < MinPourML {
					return e, patchErr(PatchBounds, n) // water is all there is: no «0 ml of water»
				}
			}
		case OpPour:
			if op.WaterML < MinPourML || op.WaterML > MaxPatchWaterML || op.ContainerID < 0 || badNumber(op.Fraction) ||
				(op.Fraction != 0 && (op.Fraction < MinPourFraction || op.Fraction > MaxPourFraction)) {
				return e, patchErr(PatchBounds, n)
			}
			w := MealWater{ContainerID: op.ContainerID, Fraction: op.Fraction}
			if op.ContainerID == 0 {
				w.Fraction = 0
			}
			if out.Water != nil {
				w.WaterOnly = out.Water.WaterOnly
				if out.Water.ContainerID == op.ContainerID {
					w.Name = out.Water.Name
				}
			}
			if t := strings.TrimSpace(op.Text); t != "" && op.ContainerID > 0 {
				w.Name = t // the server names the container (the app's pours come without)
			}
			out.Water = &w
			out.WaterML = op.WaterML
		case OpEatenAt:
			if op.EatenAt.IsZero() {
				return e, patchErr(PatchBounds, n)
			}
			out.EatenAt = op.EatenAt
		case OpDescription:
			t := strings.TrimSpace(op.Text)
			if l := utf8.RuneCountInString(t); l == 0 || l > MaxDescRunes {
				return e, patchErr(PatchBounds, n)
			}
			out.Description = t
		case OpConfidence:
			c := ParseConfidence(string(op.Confidence))
			if c == "" {
				return e, patchErr(PatchBounds, n)
			}
			out.Confidence = c
		default:
			return e, patchErr(PatchBounds, n)
		}
	}
	if leftWater && !p.has(OpDescription) {
		// The title was the water's («Вода · Зелёная бутылка · 750 мл»): the meal's is its items now.
		names := make([]string, 0, len(out.Items))
		for _, it := range out.Items {
			names = append(names, it.Name)
		}
		if t := clipDesc(strings.Join(names, ", ")); t != "" {
			out.Description = t
		}
	}
	SyncWaterItem(&out)
	out.SumTotals()
	return out, nil
}

// waterEdit is op n of a patch on a water-only proposal (out.Water.WaterOnly, its water item key):
//   - set_grams of the water item, scale of it (or of everything), and set_item that keeps it without energy
//     are the amount of water (in 10..5000 ml, the share of the container scaled or dropped); the item's name
//     stays the water's;
//   - add_item makes it a meal: the water item goes, the water stays as the meal's (from the container);
//   - set_item with energy over the water item makes it that item: it was not water (the water goes).
//
// done = the op is fully applied here; else the caller applies it as usual (out may have left water-only).
func waterEdit(out *MealEntry, op PatchOp, waterKey string, n int) (done bool, err error) {
	setML := func(ml float64) error {
		if badNumber(ml) {
			return patchErr(PatchBounds, n)
		}
		v := int(math.Round(ml))
		if v < MinPourML || v > MaxPatchWaterML {
			return patchErr(PatchBounds, n)
		}
		out.WaterML = v
		return nil
	}
	w := *out.Water
	switch op.Op {
	case OpSetGrams:
		if op.Key != waterKey {
			return false, nil // an unknown key: the usual error
		}
		if badNumber(op.Grams) || Round1(op.Grams) <= 0 {
			return false, patchErr(PatchBounds, n)
		}
		if err := setML(op.Grams); err != nil {
			return false, err
		}
		w.Fraction = 0
	case OpScale:
		if badNumber(op.Factor) || op.Factor < MinScaleFactor || op.Factor > MaxScaleFactor {
			return false, patchErr(PatchBounds, n)
		}
		named := len(op.Keys) == 0
		for _, k := range op.Keys {
			if k != waterKey {
				return false, nil // an unknown key: the usual error
			}
			named = true
		}
		if !named {
			return false, nil
		}
		if err := setML(float64(out.WaterML) * op.Factor); err != nil {
			return false, err
		}
		if f := math.Round(w.Fraction*op.Factor*1000) / 1000; w.Fraction > 0 && f >= MinPourFraction && f <= MaxPourFraction {
			w.Fraction = f
		} else {
			w.Fraction = 0
		}
	case OpSetItem:
		if op.Key != waterKey || op.Item == nil || !CheckItem(*op.Item) {
			return false, nil // the usual errors
		}
		if it := *op.Item; it.Kcal == 0 && it.ProteinG == 0 && it.FatG == 0 && it.CarbsG == 0 && it.FiberG == 0 {
			if err := setML(it.Grams); err != nil {
				return false, err
			}
			w.Fraction = 0
			break
		}
		// Not water after all: the item is what the person wrote, and there is no water.
		out.Water, out.WaterML = nil, 0
		return false, nil
	case OpAdd:
		if op.Item == nil || !CheckItem(*op.Item) {
			return false, nil
		}
		w.WaterOnly = false
		out.Water = &w
		out.Items = slices.DeleteFunc(out.Items, func(it MealItem) bool { return it.Key == waterKey })
		return false, nil
	default:
		return false, nil
	}
	out.Water = &w
	return true, nil
}

// has reports whether the patch has an op of this name.
func (p Patch) has(name string) bool {
	for _, op := range p.Ops {
		if op.Op == name {
			return true
		}
	}
	return false
}

// clipDesc is a title of at most MaxDescRunes runes.
func clipDesc(s string) string {
	s = strings.TrimSpace(s)
	if r := []rune(s); len(r) > MaxDescRunes {
		s = strings.TrimSpace(string(r[:MaxDescRunes]))
	}
	return s
}

// SyncWaterItem keeps a water-only proposal's one item at its water: grams = WaterML, nothing else in it.
func SyncWaterItem(e *MealEntry) {
	if e.Water == nil || !e.Water.WaterOnly || len(e.Items) == 0 {
		return
	}
	it := &e.Items[0]
	it.Grams = float64(e.WaterML)
	it.Kcal, it.ProteinG, it.FatG, it.CarbsG, it.FiberG = 0, 0, 0, 0, 0
}

// PourML is the amount of a share of a container: round(volume × fraction), within MinPourML..MaxPatchWaterML;
// 0 when the volume or the share is not usable.
func PourML(volumeML int, fraction float64) int {
	if volumeML <= 0 || badNumber(fraction) || fraction < MinPourFraction || fraction > MaxPourFraction {
		return 0
	}
	ml := int(math.Round(float64(volumeML) * fraction))
	return min(max(ml, MinPourML), MaxPatchWaterML)
}

// OnlyOps reports whether every op of the patch is one of names.
func (p Patch) OnlyOps(names ...string) bool {
	for _, op := range p.Ops {
		ok := false
		for _, n := range names {
			if op.Op == n {
				ok = true
				break
			}
		}
		if !ok {
			return false
		}
	}
	return true
}

// SameProposal reports whether two proposals have the same items, water and confidence (a patch that
// changes none of them changes nothing a chip could promise).
func SameProposal(a, b MealEntry) bool {
	if a.WaterML != b.WaterML || a.Confidence != b.Confidence || len(a.Items) != len(b.Items) {
		return false
	}
	if (a.Water == nil) != (b.Water == nil) || (a.Water != nil && (a.Water.ContainerID != b.Water.ContainerID || a.Water.Fraction != b.Water.Fraction)) {
		return false
	}
	for i := range a.Items {
		x, y := a.Items[i], b.Items[i]
		if x.Name != y.Name || x.Grams != y.Grams || x.Kcal != y.Kcal || x.ProteinG != y.ProteinG ||
			x.FatG != y.FatG || x.CarbsG != y.CarbsG || x.FiberG != y.FiberG {
			return false
		}
	}
	return true
}

// ModelItemPlausible reports whether an item the model adds or substitutes in a patch could be food:
// no more than 9.5 kcal a gram (+5), no more macros than mass (+5 %, +1 g).
func ModelItemPlausible(it MealItem) bool {
	return it.Kcal <= 9.5*it.Grams+5 && it.ProteinG+it.FatG+it.CarbsG <= 1.05*it.Grams+1
}

// CheckModelPatch checks a patch the model made for a chip of the proposal e (ADR-0004 §2.2): at most
// MaxPatchOps ops and MaxPatchAddsModel added items, plausible items, a trial run that succeeds and changes
// the items, the water or the confidence. def marks the default option of a question: everything but its
// confidence is dropped, and it may change nothing. The patch to store comes back; an error means the chip
// asks the AI instead.
func CheckModelPatch(e MealEntry, p Patch, def bool) (Patch, error) {
	if def {
		keep := make([]PatchOp, 0, 1)
		for _, op := range p.Ops {
			if op.Op == OpConfidence && ParseConfidence(string(op.Confidence)) != "" {
				keep = []PatchOp{{Op: OpConfidence, Confidence: ParseConfidence(string(op.Confidence))}}
			}
		}
		p.Ops = keep
		return p, nil
	}
	if len(p.Ops) == 0 {
		return p, patchErr(PatchEmpty, -1)
	}
	if len(p.Ops) > MaxPatchOps {
		return p, patchErr(PatchBounds, -1)
	}
	adds := 0
	for n, op := range p.Ops {
		switch op.Op {
		case OpAdd, OpSetItem:
			if op.Op == OpAdd {
				adds++
			}
			if op.Item == nil || !ModelItemPlausible(*op.Item) {
				return p, patchErr(PatchBounds, n)
			}
		case OpSetGrams, OpScale, OpRemove, OpWater, OpPour, OpConfidence:
		default:
			return p, patchErr(PatchBounds, n) // the model does not move the time or rename the meal
		}
	}
	if adds > MaxPatchAddsModel {
		return p, patchErr(PatchBounds, -1)
	}
	after, err := ApplyPatch(e, p)
	if err != nil {
		return p, err
	}
	if SameProposal(e, after) {
		return p, patchErr(PatchEmpty, -1)
	}
	return p, nil
}
