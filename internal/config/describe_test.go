package config

import "testing"

func TestServiceHost(t *testing.T) {
	for in, want := range map[string]string{
		"https://api.openai.com/v1":                        "api.openai.com",
		"https://llm.example.org:8443/v1":                  "llm.example.org:8443",
		"http://ollama:11434/v1":                           "ollama:11434",
		"http://litellm:4000/v1":                           "litellm:4000",
		"http://10.0.0.5:4000/v1":                          "10.0.0.5:4000",
		"http://whisper.whisper.svc.cluster.local:8000/v1": "whisper.whisper.svc.cluster.local:8000",
		"":          "",
		"not a url": "",
	} {
		if got := serviceHost(in); got != want {
			t.Errorf("serviceHost(%q) = %q, want %q", in, got, want)
		}
	}
}

// The provider is named by the hosts it is reached at, never guessed to be the operator's own: a gateway in
// the operator's network (LiteLLM, one-api) may forward everything to a cloud. Only the operator's word says
// it stays there.
func TestAIProviderName(t *testing.T) {
	c := &Config{LLMProvider: LLMAnthropic, OpenAISelfHosted: true, OpenAIProviderName: "ignored on Claude"}
	if c.AIProviderName() != "Anthropic (Claude)" || c.AIKind() != "anthropic" || c.AIHosts() != "" || c.AISelfHosted() {
		t.Fatalf("claude: %q %q %q %v", c.AIProviderName(), c.AIKind(), c.AIHosts(), c.AISelfHosted())
	}
	c = &Config{LLMProvider: LLMOpenAI, OpenAIBaseURL: "https://api.openai.com/v1", OpenAIVisionBaseURL: "https://api.openai.com/v1"}
	if c.AIProviderName() != "OpenAI-совместимая модель (api.openai.com)" || c.AIKind() != "openai" || c.AIHosts() != "api.openai.com" {
		t.Fatalf("openai: %q %q %q", c.AIProviderName(), c.AIKind(), c.AIHosts())
	}
	c.OpenAIVisionBaseURL = "http://ollama:11434/v1"
	if c.AIProviderName() != "OpenAI-совместимые модели (api.openai.com, ollama:11434)" || c.AIHosts() != "api.openai.com, ollama:11434" {
		t.Fatalf("two servers: %q %q", c.AIProviderName(), c.AIHosts())
	}
	for _, gw := range []string{"http://litellm:4000/v1", "http://one-api:3000/v1", "https://llm-gw.internal/v1", "http://10.0.0.5:4000/v1"} {
		c := &Config{LLMProvider: LLMOpenAI, OpenAIBaseURL: gw, OpenAIVisionBaseURL: gw}
		want := "OpenAI-совместимая модель (" + serviceHost(gw) + ")"
		if c.AIProviderName() != want || c.AIHosts() != serviceHost(gw) || c.AISelfHosted() {
			t.Errorf("a gateway %s is not called the operator's own: %q %q %v", gw, c.AIProviderName(), c.AIHosts(), c.AISelfHosted())
		}
	}
	c = &Config{LLMProvider: LLMOpenAI, OpenAIBaseURL: "http://ollama:11434/v1", OpenAIVisionBaseURL: "http://ollama:11434/v1", OpenAISelfHosted: true}
	if c.AIProviderName() != "OpenAI-совместимая модель на сервере оператора (ollama:11434)" || !c.AISelfHosted() {
		t.Fatalf("declared own server: %q %v", c.AIProviderName(), c.AISelfHosted())
	}
	c.OpenAIProviderName = "Ollama"
	if c.AIProviderName() != "Ollama (ollama:11434)" {
		t.Fatalf("named: %q", c.AIProviderName())
	}
	c.FakeAgent = true
	if c.AIProviderName() != "нет — тестовый режим без ИИ" || c.AIKind() != "none" || c.AISelfHosted() || c.AIHosts() != "" {
		t.Fatalf("fake: %q %q", c.AIProviderName(), c.AIKind())
	}
}

func TestVoiceHost(t *testing.T) {
	c := &Config{WhisperBaseURL: "http://whisper.whisper.svc.cluster.local:8000/v1"}
	if c.VoiceHost() != "whisper.whisper.svc.cluster.local:8000" || c.VoiceSelfHosted() {
		t.Fatalf("undeclared: %q %v", c.VoiceHost(), c.VoiceSelfHosted())
	}
	c.WhisperSelfHosted = true
	if !c.VoiceSelfHosted() {
		t.Fatal("declared")
	}
	if (&Config{WhisperSelfHosted: true}).VoiceSelfHosted() {
		t.Fatal("no voice, nothing self-hosted")
	}
}
