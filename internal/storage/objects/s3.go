package objects

import (
	"bytes"
	"context"
	"crypto/tls"
	"fmt"
	"io"
	"net/http"

	"github.com/minio/minio-go/v7"
	"github.com/minio/minio-go/v7/pkg/credentials"
)

// Config is an S3-compatible bucket (STORAGE_BACKEND=s3: S3_ENDPOINT, S3_BUCKET, …; the old MINIO_* names
// are read as well).
type Config struct {
	Endpoint    string // host:port
	AccessKey   string
	SecretKey   string
	Bucket      string
	Region      string
	UseSSL      bool
	InsecureTLS bool
}

// New builds the client of an S3-compatible bucket. It performs NO network I/O — only configuration errors
// are returned. Call EnsureBucket to probe the backend.
func New(cfg Config) (*Client, error) {
	opts := &minio.Options{
		Creds:  credentials.NewStaticV4(cfg.AccessKey, cfg.SecretKey, ""),
		Secure: cfg.UseSSL,
		Region: cfg.Region,
	}
	if cfg.UseSSL && cfg.InsecureTLS {
		opts.Transport = &http.Transport{
			TLSClientConfig: &tls.Config{InsecureSkipVerify: true}, //nolint:gosec // S3_INSECURE_TLS: an in-cluster self-signed endpoint, by the operator's choice
		}
	}
	mc, err := minio.New(cfg.Endpoint, opts)
	if err != nil {
		return nil, fmt.Errorf("s3 client: %w", err)
	}
	return newClient(&s3Backend{mc: mc, bucket: cfg.Bucket, endpoint: cfg.Endpoint}), nil
}

type s3Backend struct {
	mc       *minio.Client
	bucket   string
	endpoint string
}

func (b *s3Backend) kind() string     { return "s3" }
func (b *s3Backend) describe() string { return "s3 " + b.endpoint + "/" + b.bucket }

func (b *s3Backend) probe(ctx context.Context) error {
	ok, err := b.mc.BucketExists(ctx, b.bucket)
	if err != nil {
		return err
	}
	if ok {
		return nil
	}
	return b.mc.MakeBucket(ctx, b.bucket, minio.MakeBucketOptions{})
}

func (b *s3Backend) put(ctx context.Context, key string, data []byte, mime string) error {
	_, err := b.mc.PutObject(ctx, b.bucket, key, bytes.NewReader(data), int64(len(data)),
		minio.PutObjectOptions{ContentType: mime})
	return err
}

func (b *s3Backend) get(ctx context.Context, key string) ([]byte, string, error) {
	obj, err := b.mc.GetObject(ctx, b.bucket, key, minio.GetObjectOptions{})
	if err != nil {
		return nil, "", err
	}
	defer obj.Close()
	info, err := obj.Stat()
	if err != nil {
		if minio.ToErrorResponse(err).Code == "NoSuchKey" {
			return nil, "", fmt.Errorf("stat %s: %w: %w", key, ErrNotFound, err)
		}
		return nil, "", fmt.Errorf("stat %s: %w", key, err)
	}
	data, err := io.ReadAll(obj)
	if err != nil {
		return nil, "", err
	}
	return data, info.ContentType, nil
}

func (b *s3Backend) remove(ctx context.Context, key string) error {
	err := b.mc.RemoveObject(ctx, b.bucket, key, minio.RemoveObjectOptions{})
	if err == nil {
		return nil
	}
	resp := minio.ToErrorResponse(err)
	switch {
	case resp.Code == "NoSuchKey":
		return nil
	case resp.StatusCode >= 400 && resp.StatusCode < 500:
		// The backend answered and refused this one request (access, a bad key): not an outage.
		return fmt.Errorf("%w: %w", errRefused, err)
	}
	return err
}
