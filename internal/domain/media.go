package domain

// ImageBlob is a single image we want to feed to the LLM.
type ImageBlob struct {
	MimeType string
	Data     []byte
}
