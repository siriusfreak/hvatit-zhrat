package openfoodfacts

import (
	"context"
	"net/http"
	"net/http/httptest"
	"testing"
)

// A drink or sauce sold only in another country is a different recipe:
// the French Powerade record said 45 kcal, the German drink is 18.
func TestSoldOnlyElsewhere(t *testing.T) {
	cases := []struct {
		countries string
		want      bool
	}{
		{"en:france", true},
		{"en:france,en:belgium", true},
		{"en:germany", false},
		{"en:france,en:germany", false},
		{"", false}, // no data is not evidence of anything
	}
	for _, c := range cases {
		p := Product{Countries: c.countries}
		if got := p.SoldOnlyElsewhere("en:germany"); got != c.want {
			t.Errorf("SoldOnlyElsewhere(%q) = %v, want %v", c.countries, got, c.want)
		}
	}
	if (Product{Countries: "en:france"}).SoldOnlyElsewhere("") {
		t.Error("without a target country nothing is 'elsewhere'")
	}
}

// Open Food Facts asks every app to name itself: the configured User-Agent is what every request carries.
func TestUserAgent(t *testing.T) {
	var got string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got = r.Header.Get("User-Agent")
		w.WriteHeader(http.StatusNotFound)
	}))
	defer srv.Close()
	c := New("ivanov-food/1.0 (+https://food.example.org)")
	c.base = srv.URL
	if _, err := c.LookupBarcode(context.Background(), "4600000000000"); err == nil {
		t.Fatal("404 must be an error")
	}
	if got != "ivanov-food/1.0 (+https://food.example.org)" || c.UserAgent() != got {
		t.Fatalf("User-Agent %q", got)
	}
	if New(" ").UserAgent() != DefaultUserAgent {
		t.Fatal("the default")
	}
}
