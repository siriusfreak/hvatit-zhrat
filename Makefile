# hvatit-zhrat: the Telegram bot (`foodbot`) and the backend of the phone app (`foodbot api`), one image; the
# app itself is in app/. `make help` lists the targets. Running your own server: deploy/ and docs/selfhost.md.

# Local settings (REGISTRY, KUBE_CONTEXT, NS, API_DEPLOY, BOT_DEPLOY, DEPLOY_NOTE, HZ_SERVER), never part of the
# public tree: a private overlay, of a fork or of the official instance, keeps them in private/local.mk.
-include private/local.mk

# The image. No default registry: `make image TAG=… REGISTRY=ghcr.io/<you>` (or REGISTRY in private/local.mk).
REGISTRY ?=
IMAGE    ?= $(if $(REGISTRY),$(REGISTRY)/,)hvatit-zhrat
TAG      ?= latest

# Kubernetes (`make logs`, `make all`): kubectl's current context unless KUBE_CONTEXT names one, and the
# namespace and Deployments of deploy/kubernetes.
KUBE_CONTEXT ?=
KUBE         ?= kubectl$(if $(KUBE_CONTEXT), --context $(KUBE_CONTEXT))
NS           ?= hvatit
API_DEPLOY   ?= hvatit-api
BOT_DEPLOY   ?= hvatit-bot
DEPLOY_NOTE  ?= Your own server: deploy/compose (Docker Compose) or deploy/kubernetes, see docs/selfhost.md.

# The server compiled into the app builds below (ADR-0002 O2): empty = the app starts with the choice of a server.
HZ_SERVER ?=

# `make api` / `make dev-up`: the local Postgres and MinIO of docker-compose.yml. Development values, not
# secrets: they only open containers on this machine.
DEV_DATABASE_URL   ?= postgres://postgres:postgres@localhost:5432/foodbot?sslmode=disable
DEV_MINIO_ENDPOINT ?= localhost:9000
DEV_MINIO_USER     ?= hvatit-dev
DEV_MINIO_PASSWORD ?= hvatit-dev-secret
DEV_USER_ID        ?= -1
GRPC_ADDR          ?= :9090
HTTP_ADDR          ?= :8080

# `make test-db`: a throwaway Postgres for the tests that need one.
TEST_PG_NAME ?= hvatit-zhrat-test-pg
TEST_PG_PORT ?= 55439

.PHONY: build push image require-registry deploy all logs logs-api proto test test-db dev-up dev-down api \
        desktop ios-sim android release-ios release-android help

build:
	docker build --platform linux/amd64 --build-arg VERSION=$(TAG) -t $(IMAGE):$(TAG) .

push: require-registry build
	docker push $(IMAGE):$(TAG)

# The image a server runs: one tag per build (e.g. TAG=$$(date +%Y%m%d%H%M)), then that tag where the server is
# deployed (`make deploy` says where). Pushing needs a `docker login` to the registry.
image: require-registry
	@if [ -z "$(TAG)" ] || [ "$(TAG)" = latest ]; then \
		echo "usage: make image TAG=<new tag>, e.g. TAG=$$(date +%Y%m%d%H%M)"; exit 1; fi
	docker buildx build --platform linux/amd64 --build-arg VERSION=$(TAG) -t $(IMAGE):$(TAG) --push .

require-registry:
	@if [ -z "$(REGISTRY)" ]; then \
		echo "REGISTRY is not set: make $(MAKECMDGOALS) REGISTRY=<registry host[/namespace]>, e.g. REGISTRY=ghcr.io/<you>" >&2; \
		echo "(or set it in private/local.mk)" >&2; \
		exit 2; \
	fi

deploy:
	@echo "$(DEPLOY_NOTE)"

# Build + push + force a rolling restart of the bot, so that the new image is pulled even if the tag stays at
# :latest.
all: push deploy
	$(KUBE) -n $(NS) rollout restart deployment/$(BOT_DEPLOY)

logs:
	$(KUBE) -n $(NS) logs deployment/$(BOT_DEPLOY) --tail=200 -f

logs-api:
	$(KUBE) -n $(NS) logs deployment/$(API_DEPLOY) --tail=200 -f

# Go code of proto/hvatit/v1 into gen/go (committed). The plugins are pinned in go.mod (`go tool`).
proto:
	buf generate

# Unit tests; the Postgres ones run when FOODBOT_TEST_DATABASE_URL is set (or use `make test-db`).
test:
	go test ./...

test-db:
	@docker rm -f $(TEST_PG_NAME) >/dev/null 2>&1 || true
	docker run -d --name $(TEST_PG_NAME) -e POSTGRES_PASSWORD=postgres -e POSTGRES_DB=foodbot \
		-p $(TEST_PG_PORT):5432 postgres:16-alpine >/dev/null
	@until docker exec $(TEST_PG_NAME) pg_isready -U postgres -q; do sleep 1; done; sleep 1
	FOODBOT_TEST_DATABASE_URL=postgres://postgres:postgres@localhost:$(TEST_PG_PORT)/foodbot?sslmode=disable \
		go test ./...; status=$$?; docker rm -f $(TEST_PG_NAME) >/dev/null; exit $$status

# Local Postgres and MinIO for `make api`.
dev-up:
	docker compose up -d postgres minio

dev-down:
	docker compose stop postgres minio

# The API on this machine: no login (every call is user DEV_USER_ID, an approved admin with consent),
# deterministic drafts without an LLM, gRPC reflection for grpcurl. Needs `make dev-up` first.
#   grpcurl -plaintext localhost:9090 hvatit.v1.AccountService/GetMe
#   open http://localhost:8080/
api:
	HZ_AUTH=off HZ_FAKE_AGENT=1 HZ_REFLECTION=1 HZ_DEV_USER_ID=$(DEV_USER_ID) \
	GRPC_ADDR=$(GRPC_ADDR) HTTP_ADDR=$(HTTP_ADDR) \
	DATABASE_URL='$(DEV_DATABASE_URL)' \
	MINIO_ENDPOINT=$(DEV_MINIO_ENDPOINT) MINIO_ACCESS_KEY=$(DEV_MINIO_USER) MINIO_SECRET_KEY=$(DEV_MINIO_PASSWORD) \
	MINIO_USE_SSL=false MINIO_BUCKET=foodbot \
	PUBLIC_BASE_URL=http://localhost:8080 LOG_LEVEL=debug \
	go run ./cmd/foodbot api

# The apps with the server above compiled in (HZ_SERVER). ARGS go to the script: `make android ARGS='--flavor auto'`.
desktop:
	cd app && HZ_SERVER='$(HZ_SERVER)' cargo run -p hz-desktop -- $(ARGS)

ios-sim:
	HZ_SERVER='$(HZ_SERVER)' app/mobile/build-ios.sh sim $(ARGS)

android:
	HZ_SERVER='$(HZ_SERVER)' app/mobile/build-android.sh $(ARGS)

# Signed store builds (docs/app/RELEASE.md): the keys come from the environment, e.g.
#   HZ_BUILD_NUMBER=<next> op run --env-file=<your file> -- make release-ios ARGS='--upload xcode'
# A release refuses to start without HZ_SERVER (or HZ_ALLOW_NO_SERVER=1).
release-ios:
	HZ_SERVER='$(HZ_SERVER)' app/mobile/release-ios.sh $(ARGS)

release-android:
	HZ_SERVER='$(HZ_SERVER)' app/mobile/release-android.sh $(ARGS)

help:
	@echo "build            docker build $(IMAGE):$(TAG) (linux/amd64)"
	@echo "push, image      build and push it (REGISTRY=…, image: TAG=<new tag>)"
	@echo "deploy           where the image goes: $(DEPLOY_NOTE)"
	@echo "all              push, then restart deployment/$(BOT_DEPLOY) in $(NS)"
	@echo "logs, logs-api   follow the bot's or the API's log ($(KUBE) -n $(NS))"
	@echo "proto            gen/go from proto/ (buf)"
	@echo "test, test-db    go test ./... (test-db: with a throwaway PostgreSQL)"
	@echo "dev-up, api      local PostgreSQL and MinIO, then the API without login and without AI"
	@echo "desktop          the app in a phone-sized window (server: $(if $(HZ_SERVER),$(HZ_SERVER),none))"
	@echo "ios-sim, android debug builds of the phone apps, same server"
	@echo "release-ios, release-android   signed store builds (docs/app/RELEASE.md)"
