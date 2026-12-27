package config

import (
	"net/url"
	"slices"
	"strings"
)

// What a server tells people about itself (GetServerInfo, the consent screen, the privacy policy, ADR-0002
// O5): who recognises photos and texts, and where voice is transcribed. Nothing is guessed: a service is
// named by the host it is reached at, and it is called the operator's own only when the operator says so
// (OPENAI_SELF_HOSTED, WHISPER_SELF_HOSTED) — a gateway in the operator's network may well forward to a
// cloud provider.

// serviceHost is the host (with its port, if any) of a service URL; "" when it has none.
func serviceHost(raw string) string {
	u, err := url.Parse(strings.TrimSpace(raw))
	if err != nil {
		return ""
	}
	return u.Host
}

// AIProviderName says for people who recognises photos and texts on this server, as GetServerInfo.ai_provider
// and the consent screen name it (the AI consent is given for exactly this): «Anthropic (Claude)», or for an
// OpenAI-compatible server OPENAI_PROVIDER_NAME, else «OpenAI-совместимая модель» («… на сервере оператора»
// with OPENAI_SELF_HOSTED), with the host(s) it is reached at. With HZ_FAKE_AGENT nobody does.
func (c *Config) AIProviderName() string {
	switch {
	case c.FakeAgent:
		return "нет — тестовый режим без ИИ"
	case c.UseClaude():
		return "Anthropic (Claude)"
	}
	hosts := c.aiHosts()
	name := c.OpenAIProviderName
	if name == "" {
		name = "OpenAI-совместимая модель"
		if len(hosts) > 1 {
			name = "OpenAI-совместимые модели"
		}
		if c.OpenAISelfHosted {
			name += " на сервере оператора"
		}
	}
	if len(hosts) == 0 {
		return name
	}
	return name + " (" + strings.Join(hosts, ", ") + ")"
}

// AIKind is the kind of AI for the pages: anthropic, openai, or none (HZ_FAKE_AGENT).
func (c *Config) AIKind() string {
	switch {
	case c.FakeAgent:
		return "none"
	case c.UseClaude():
		return string(LLMAnthropic)
	}
	return string(LLMOpenAI)
}

// AIHosts are the hosts an OpenAI-compatible model is reached at, the vision model's too when it differs
// ("" on Claude or without AI).
func (c *Config) AIHosts() string {
	if c.FakeAgent || c.UseClaude() {
		return ""
	}
	return strings.Join(c.aiHosts(), ", ")
}

func (c *Config) aiHosts() []string {
	var hosts []string
	for _, u := range []string{c.OpenAIBaseURL, c.OpenAIVisionBaseURL} {
		if h := serviceHost(u); h != "" && !slices.Contains(hosts, h) {
			hosts = append(hosts, h)
		}
	}
	return hosts
}

// AISelfHosted: the operator declared (OPENAI_SELF_HOSTED) that the OpenAI-compatible model runs on their own
// servers, so photos and texts do not leave their infrastructure. Never on Claude.
func (c *Config) AISelfHosted() bool {
	return c.OpenAISelfHosted && !c.FakeAgent && !c.UseClaude()
}

// VoiceHost is the host of the speech-to-text service (WHISPER_BASE_URL); "" without voice.
func (c *Config) VoiceHost() string { return serviceHost(c.WhisperBaseURL) }

// VoiceSelfHosted: the operator declared (WHISPER_SELF_HOSTED) that speech-to-text runs on their own servers.
func (c *Config) VoiceSelfHosted() bool { return c.WhisperSelfHosted && c.WhisperBaseURL != "" }
