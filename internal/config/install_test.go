package config

import "testing"

func TestParseInstallURL(t *testing.T) {
	for _, ok := range []string{"", " https://testflight.apple.com/join/AbCd ", "https://play.google.com/apps/testing/x.y"} {
		if _, err := parseInstallURL("X", ok); err != nil {
			t.Errorf("%q: %v", ok, err)
		}
	}
	for _, bad := range []string{"http://example.org/x", "javascript:alert(1)", "example.org", "https://", "https://u:p@example.org/"} {
		if _, err := parseInstallURL("X", bad); err == nil {
			t.Errorf("%q accepted", bad)
		}
	}
}
