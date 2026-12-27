// Package openfoodfacts is a tiny REST client for https://world.openfoodfacts.org.
// We expose just two operations: barcode lookup and free-text search. Both are
// used as ADK tools by the nutrition agent.
package openfoodfacts

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"
)

// DefaultUserAgent is sent when no other is given. Open Food Facts asks every app to name itself and a
// way to reach its operator ("AppName/Version (ContactEmail or URL)"): the server passes
// OFF_USER_AGENT or "hvatit-zhrat/<version> (+<PUBLIC_BASE_URL>)".
const DefaultUserAgent = "hvatit-zhrat"

type Client struct {
	http      *http.Client
	userAgent string
	base      string // host for v2 endpoints; "" → world.openfoodfacts.org
}

// New builds the client; userAgent "" is DefaultUserAgent.
func New(userAgent string) *Client {
	if strings.TrimSpace(userAgent) == "" {
		userAgent = DefaultUserAgent
	}
	return &Client{
		http:      &http.Client{Timeout: 15 * time.Second},
		userAgent: userAgent,
		base:      "https://world.openfoodfacts.org",
	}
}

// UserAgent is what the client sends.
func (c *Client) UserAgent() string { return c.userAgent }

// Product is what we expose to the agent — a flat, KBJU-focused view of an
// Open Food Facts record. All nutrient values are per 100 g of the edible part.
type Product struct {
	Barcode    string  `json:"barcode,omitempty"`
	Name       string  `json:"name"`
	Brand      string  `json:"brand,omitempty"`
	Quantity   string  `json:"quantity,omitempty"` // e.g. "500 g"
	Kcal100g   float64 `json:"kcal_per_100g"`
	Protein100 float64 `json:"protein_g_per_100g"`
	Fat100     float64 `json:"fat_g_per_100g"`
	Carbs100   float64 `json:"carbs_g_per_100g"`
	Fiber100   float64 `json:"fiber_g_per_100g,omitempty"`
	// Countries is where the product is sold, as OFF tags ("en:germany,en:france").
	Countries string `json:"countries,omitempty"`
	Source    string `json:"source"` // always "openfoodfacts"
}

// --- barcode lookup ---

type productAPIResponse struct {
	Status  int         `json:"status"`
	Product *productDoc `json:"product"`
	StatusV string      `json:"status_verbose"`
}

type productDoc struct {
	Code        string         `json:"code"`
	ProductName string         `json:"product_name"`
	Brands      string         `json:"brands"`
	Quantity    string         `json:"quantity"`
	Nutriments  map[string]any `json:"nutriments"`
}

// LookupBarcode returns the product for the given EAN/UPC/etc. barcode, or
// ErrNotFound if OFF has no record.
func (c *Client) LookupBarcode(ctx context.Context, barcode string) (*Product, error) {
	barcode = strings.TrimSpace(barcode)
	if barcode == "" {
		return nil, errors.New("barcode is empty")
	}
	u := fmt.Sprintf("%s/api/v2/product/%s.json", c.base, url.PathEscape(barcode))
	var resp productAPIResponse
	if err := c.getJSON(ctx, u, &resp); err != nil {
		return nil, err
	}
	if resp.Status != 1 || resp.Product == nil {
		return nil, ErrNotFound
	}
	p := docToProduct(resp.Product)
	if p.Barcode == "" {
		p.Barcode = barcode
	}
	return p, nil
}

// --- search ---

type searchAPIResponse struct {
	Products []productDoc `json:"products"`
}

// Search returns up to `pageSize` products matching the free-text query.
// Only products that actually carry per-100g energy data are returned —
// without it the agent can't do anything useful.
//
// It goes to search-a-licious (search.openfoodfacts.org), the Elasticsearch
// front-end: ~0.2 s per query and no burst throttling, where the classic
// /cgi/search.pl answers 503 after a couple of quick requests. The classic
// endpoint stays as the fallback if the new one is down.
func (c *Client) Search(ctx context.Context, query string, pageSize int) ([]Product, error) {
	products, err := c.searchV2(ctx, query, pageSize)
	if err == nil {
		return products, nil
	}
	return c.searchClassic(ctx, query, pageSize)
}

type searchV2Response struct {
	Hits []struct {
		Code        string         `json:"code"`
		ProductName string         `json:"product_name"`
		Brands      any            `json:"brands"` // a string, a list, or absent
		Quantity    string         `json:"quantity"`
		Nutriments  map[string]any `json:"nutriments"`
		Countries   any            `json:"countries_tags"`
	} `json:"hits"`
}

func (c *Client) searchV2(ctx context.Context, query string, pageSize int) ([]Product, error) {
	query = strings.TrimSpace(query)
	if query == "" {
		return nil, errors.New("query is empty")
	}
	if pageSize <= 0 {
		pageSize = 5
	}
	q := url.Values{}
	q.Set("q", query)
	q.Set("page_size", fmt.Sprintf("%d", pageSize))
	q.Set("fields", "code,product_name,brands,quantity,nutriments,countries_tags")
	var resp searchV2Response
	if err := c.getJSON(ctx, "https://search.openfoodfacts.org/search?"+q.Encode(), &resp); err != nil {
		return nil, err
	}
	out := make([]Product, 0, len(resp.Hits))
	for _, h := range resp.Hits {
		p := docToProduct(&productDoc{
			Code: h.Code, ProductName: h.ProductName, Brands: brandsString(h.Brands),
			Quantity: h.Quantity, Nutriments: h.Nutriments,
		})
		if p.Kcal100g <= 0 || p.Name == "" {
			continue
		}
		p.Countries = brandsString(h.Countries) // same string-or-list shape
		out = append(out, *p)
	}
	return out, nil
}

// SoldOnlyElsewhere reports whether the record names the countries it is
// sold in and the given one is not among them. A record with no country
// data is not "elsewhere" — there is simply nothing to go on.
func (p Product) SoldOnlyElsewhere(country string) bool {
	if strings.TrimSpace(p.Countries) == "" || country == "" {
		return false
	}
	return !strings.Contains(strings.ToLower(p.Countries), strings.ToLower(country))
}

// brandsString flattens the brand field, which the API returns as a string
// for some products and as a list for others.
func brandsString(v any) string {
	switch b := v.(type) {
	case string:
		return b
	case []any:
		parts := make([]string, 0, len(b))
		for _, x := range b {
			if s, ok := x.(string); ok && s != "" {
				parts = append(parts, s)
			}
		}
		return strings.Join(parts, ",")
	}
	return ""
}

func (c *Client) searchClassic(ctx context.Context, query string, pageSize int) ([]Product, error) {
	query = strings.TrimSpace(query)
	if query == "" {
		return nil, errors.New("query is empty")
	}
	if pageSize <= 0 {
		pageSize = 5
	}
	q := url.Values{}
	q.Set("search_terms", query)
	q.Set("search_simple", "1")
	q.Set("action", "process")
	q.Set("json", "1")
	q.Set("page_size", fmt.Sprintf("%d", pageSize))
	u := fmt.Sprintf("%s/cgi/search.pl?%s", c.base, q.Encode())

	var resp searchAPIResponse
	if err := c.getJSON(ctx, u, &resp); err != nil {
		return nil, err
	}
	out := make([]Product, 0, len(resp.Products))
	for i := range resp.Products {
		p := docToProduct(&resp.Products[i])
		if p.Kcal100g <= 0 || p.Name == "" {
			continue
		}
		out = append(out, *p)
	}
	return out, nil
}

// --- helpers ---

var ErrNotFound = errors.New("product not found")

func (c *Client) getJSON(ctx context.Context, urlStr string, out any) error {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, urlStr, nil)
	if err != nil {
		return err
	}
	req.Header.Set("User-Agent", c.userAgent)
	req.Header.Set("Accept", "application/json")
	resp, err := c.http.Do(req)
	if err != nil {
		return fmt.Errorf("openfoodfacts get: %w", err)
	}
	defer resp.Body.Close()
	if resp.StatusCode == http.StatusNotFound {
		return ErrNotFound
	}
	if resp.StatusCode/100 != 2 {
		body, _ := io.ReadAll(io.LimitReader(resp.Body, 1024))
		return fmt.Errorf("openfoodfacts %d: %s", resp.StatusCode, string(body))
	}
	if err := json.NewDecoder(resp.Body).Decode(out); err != nil {
		return fmt.Errorf("decode: %w", err)
	}
	return nil
}

func docToProduct(d *productDoc) *Product {
	return &Product{
		Barcode:    d.Code,
		Name:       strings.TrimSpace(d.ProductName),
		Brand:      firstBrand(d.Brands),
		Quantity:   strings.TrimSpace(d.Quantity),
		Kcal100g:   numFromNutriments(d.Nutriments, "energy-kcal_100g", "energy-kcal_value"),
		Protein100: numFromNutriments(d.Nutriments, "proteins_100g"),
		Fat100:     numFromNutriments(d.Nutriments, "fat_100g"),
		Carbs100:   numFromNutriments(d.Nutriments, "carbohydrates_100g"),
		Fiber100:   numFromNutriments(d.Nutriments, "fiber_100g", "fibre_100g"),
		Source:     "openfoodfacts",
	}
}

func firstBrand(s string) string {
	if s == "" {
		return ""
	}
	if i := strings.IndexByte(s, ','); i >= 0 {
		return strings.TrimSpace(s[:i])
	}
	return strings.TrimSpace(s)
}

// numFromNutriments looks for the first key that yields a numeric value.
// OFF nutriments can be float64, json.Number, or a string — we tolerate all.
func numFromNutriments(m map[string]any, keys ...string) float64 {
	for _, k := range keys {
		v, ok := m[k]
		if !ok {
			continue
		}
		switch x := v.(type) {
		case float64:
			return x
		case json.Number:
			f, err := x.Float64()
			if err == nil {
				return f
			}
		case string:
			var f float64
			if _, err := fmt.Sscanf(x, "%f", &f); err == nil {
				return f
			}
		}
	}
	return 0
}
