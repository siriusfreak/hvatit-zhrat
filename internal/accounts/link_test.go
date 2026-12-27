package accounts

import (
	"strings"
	"testing"
)

func TestNormalizeCode(t *testing.T) {
	cases := []struct {
		in, want string
		ok       bool
	}{
		{"HZ7K-3MQ9", "HZ7K3MQ9", true},
		{"hz7k3mq9", "HZ7K3MQ9", true},
		{"  hz7k 3mq9 ", "HZ7K3MQ9", true},
		{"HZ7K—3MQ9", "HZ7K3MQ9", true}, // an em dash from a phone keyboard
		{"OIL0-1234", "01101234", true}, // O → 0, I and L → 1
		{"oil0-1234", "01101234", true},
		{"НZ7К-3МQ9", "HZ7K3MQ9", true}, // Cyrillic Н, К, М typed on a Russian layout
		{"зАВЕ-КМНР", "3ABEKMHP", true}, // more look-alikes
		{"https://food.example.org/link?code=HZ7K-3MQ9", "HZ7K3MQ9", true},
		{"ru.siriusfrk.hvatit:/link?code=hz7k-3mq9&from=bot", "HZ7K3MQ9", true},
		// The bot's link: the key in the fragment.
		{"https://food.example.org/link#code=HZ7K-3MQ9", "HZ7K3MQ9", true},
		{"HZ7K-3MQ", "", false},   // 7 characters
		{"HZ7K-3MQ99", "", false}, // 9 characters
		{"HZ7U-3MQ9", "", false},  // U is not in the alphabet
		{"HZ7K-3MQ!", "", false},
		{"ЖZ7K-3MQ9", "", false}, // a Cyrillic letter without a Latin twin
		{"", "", false},
	}
	for _, c := range cases {
		got, ok := NormalizeCode(c.in)
		if got != c.want || ok != c.ok {
			t.Errorf("NormalizeCode(%q) = %q, %v; want %q, %v", c.in, got, ok, c.want, c.ok)
		}
	}
}

func TestNewCode(t *testing.T) {
	seen := map[string]bool{}
	for i := 0; i < 2000; i++ {
		c, err := NewCode()
		if err != nil {
			t.Fatal(err)
		}
		if len(c) != 8 {
			t.Fatalf("length of %q", c)
		}
		for _, r := range c {
			if !strings.ContainsRune(crockford, r) {
				t.Fatalf("%q has %q, not in the alphabet", c, r)
			}
		}
		if norm, ok := NormalizeCode(FormatCode(c)); !ok || norm != c {
			t.Fatalf("a drawn code must survive formatting and normalisation: %q → %q %v", c, norm, ok)
		}
		if seen[c] {
			t.Fatalf("40 random bits repeated within 2000 draws: %q", c)
		}
		seen[c] = true
	}
	if got := FormatCode("HZ7K3MQ9"); got != "HZ7K-3MQ9" {
		t.Fatalf("FormatCode %q", got)
	}
	if hashCode("HZ7K3MQ9") == nil || string(hashCode("HZ7K3MQ9")) == string(hashCode("HZ7K3MQ8")) {
		t.Fatal("hash")
	}
}

func TestDisplayName(t *testing.T) {
	cases := []struct {
		id   Identity
		want string
	}{
		{Identity{Name: "  Павел   Иванов ", Username: "pavel"}, "Павел Иванов"},
		{Identity{Username: "pavel", Email: "p@example.org"}, "pavel"},
		{Identity{Email: "anna.k@example.org"}, "anna.k"},
		{Identity{}, "Без имени"},
		{Identity{Name: "a\x00b\nc"}, "a b c"},
		{Identity{Name: strings.Repeat("я", 100)}, strings.Repeat("я", 64)},
	}
	for _, c := range cases {
		if got := DisplayNameOf(c.id); got != c.want {
			t.Errorf("DisplayNameOf(%+v) = %q, want %q", c.id, got, c.want)
		}
	}
}
