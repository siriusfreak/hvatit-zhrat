# The compiler runs on the build host and cross-compiles (pure Go, CGO off): `buildx --platform linux/amd64`
# on an arm64 Mac needs no emulation.
FROM --platform=$BUILDPLATFORM golang:1.27-alpine AS builder

WORKDIR /app
COPY go.mod go.sum ./
RUN go mod download
COPY . .
# The tag of the image, reported by GetServerInfo and the startup log (`make image TAG=…` passes it).
ARG VERSION=dev
ARG TARGETOS=linux
ARG TARGETARCH=amd64
RUN CGO_ENABLED=0 GOOS=$TARGETOS GOARCH=$TARGETARCH \
    go build -trimpath -ldflags "-s -w -X main.version=${VERSION}" -o /foodbot ./cmd/foodbot

FROM alpine:3.24

RUN apk add --no-cache ca-certificates tzdata
COPY --from=builder /foodbot /usr/local/bin/foodbot

# Not root. 65532 is what deploy/kubernetes runs it as (runAsUser), so the image and the pod agree; nothing is
# written outside /tmp.
USER 65532:65532

# `foodbot` is the Telegram bot, `foodbot api` the app's gRPC API (9090) and web pages (8080).
EXPOSE 9090 8080
ENTRYPOINT ["foodbot"]
