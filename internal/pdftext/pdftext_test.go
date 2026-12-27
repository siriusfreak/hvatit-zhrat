package pdftext

import (
	"errors"
	"os"
	"strings"
	"testing"
)

// A real-world-shaped receipt PDF (Chromium print-to-PDF: subset TrueType
// fonts + ToUnicode CMap, exactly what e-receipt generators emit) must come
// back as readable Cyrillic in reading order.
func TestExtractCyrillicReceipt(t *testing.T) {
	data := read(t, "testdata/receipt_text.pdf")
	got, err := Extract(data)
	if err != nil {
		t.Fatalf("Extract: %v", err)
	}
	for _, want := range []string{
		"ПЯТЁРОЧКА",
		"Хлеб ЦЕЛЬНОЗЕРНОВОЙ",
		"Молоко ПРОСТОКВАШИНО 3,2%",
		"18.09.2026 19:42",
		"772,15",
	} {
		if !strings.Contains(got, want) {
			t.Errorf("extracted text is missing %q\n--- got ---\n%s", want, got)
		}
	}
	// Reading order: the shop name comes before the total, not after.
	if i, j := strings.Index(got, "ПЯТЁРОЧКА"), strings.Index(got, "ИТОГ"); i > j {
		t.Errorf("lines are out of reading order: shop at %d, total at %d", i, j)
	}
}

// Retail tills encrypt their e-receipts with an EMPTY user password (REWE's
// do), and the text reader then tries to inflate ciphertext and panics on
// "zlib: invalid header" — this is the very first real receipt the bot was
// given, and it failed. Extract has to strip the encryption and read on.
//
// The test asserts BOTH halves so it cannot pass vacuously: the bare reader
// must still fail on this fixture, and Extract must still succeed.
func TestExtractEncryptedReceipt(t *testing.T) {
	data := read(t, "testdata/receipt_encrypted.pdf")
	if _, err := extract(data); err == nil {
		t.Fatal("fixture no longer reproduces the bug: the bare reader handled it")
	}
	got, err := Extract(data)
	if err != nil {
		t.Fatalf("Extract on an encrypted receipt: %v", err)
	}
	for _, want := range []string{"ПЯТЁРОЧКА", "Хлеб ЦЕЛЬНОЗЕРНОВОЙ", "772,15"} {
		if !strings.Contains(got, want) {
			t.Errorf("decrypted text is missing %q\n--- got ---\n%s", want, got)
		}
	}
}

// A document locked with a real password is a dead end, and the user should
// be told THAT rather than "the file is broken".
func TestExtractPasswordProtected(t *testing.T) {
	_, err := Extract(read(t, "testdata/receipt_password.pdf"))
	if !errors.Is(err, errNeedsPassword) {
		t.Fatalf("want errNeedsPassword, got %v", err)
	}
}

// A scan (image-only PDF) parses without error but has nothing to read — the
// caller must be able to tell that apart from a broken file so it can ask for
// a photo instead of showing a parse error.
func TestExtractScanHasNoTextLayer(t *testing.T) {
	data := read(t, "testdata/receipt_scan.pdf")
	_, err := Extract(data)
	if !errors.Is(err, ErrNoTextLayer) {
		t.Fatalf("want ErrNoTextLayer, got %v", err)
	}
}

// Garbage must never panic the bot: the parser indexes into data it decoded
// from the file, so malformed input is a live crash risk.
func TestExtractGarbageIsAnErrorNotAPanic(t *testing.T) {
	cases := map[string][]byte{
		"empty":     {},
		"not a pdf": []byte("just some text, definitely not a pdf"),
		"truncated": []byte("%PDF-1.4\n1 0 obj<</Type/Catalog>>endobj\ntrailer<</Root 1 0 R>>"),
		"header only, random tail": append([]byte("%PDF-1.7\n"),
			[]byte{0x00, 0xff, 0x10, 0x9a, 0x2c, 0x00, 0x01, 0xde, 0xad, 0xbe, 0xef}...),
	}
	for name, data := range cases {
		t.Run(name, func(t *testing.T) {
			if _, err := Extract(data); err == nil {
				t.Fatal("want an error, got nil")
			}
		})
	}
}

func read(t *testing.T, path string) []byte {
	t.Helper()
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("read fixture: %v", err)
	}
	return data
}
