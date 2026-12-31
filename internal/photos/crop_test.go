package photos

import "testing"

// Crops are rendered on the grid their cache key names (ADR-0005 thumbnails): two that differ past it are one.
func TestCropSnapped(t *testing.T) {
	a := Crop{X: 0.30004, Y: 0.1, W: 0.39996, H: 0.8}.Snapped()
	b := Crop{X: 0.3, Y: 0.10004, W: 0.4, H: 0.79996}.Snapped()
	if a != b || a != (Crop{X: 0.3, Y: 0.1, W: 0.4, H: 0.8}) {
		t.Fatalf("snapped %+v %+v", a, b)
	}
	if !a.Valid() {
		t.Fatal("a snapped crop is valid")
	}
	if (Crop{X: 0.0004, Y: 0, W: 0.0004, H: 1}).Snapped().Valid() {
		t.Error("a crop under the grid's step has no width")
	}
}
