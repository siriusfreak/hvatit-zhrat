# Contributing to «Хватит жрать»

Thanks for taking the time. This is a small project with a small set of maintainers, so a short conversation
before a large change saves everybody time. Issues and pull requests may be written in English or Russian.

## Ways to help

- **Report a bug.** Open an issue: what you did, what you expected, what happened, the versions (the app's
  version from Settings, the server's from the server card or `docker compose logs api | head`), your setup (Docker
  Compose or Kubernetes, `HZ_AUTH`, the AI provider), and logs with personal data removed.
- **Propose a feature.** Open an issue first and say what problem it solves for the people who keep a diary.
  Features that only make sense for one installation are better kept in your fork or in `PAGES_DIR` templates.
- **Report a security problem privately.** Never in a public issue: see [SECURITY.md](SECURITY.md).
- **Send a pull request.** Small fixes are welcome directly. For a new screen, a new gRPC method, a schema change,
  a new dependency or a new integration, open an issue first so the design can be agreed before you write it.

## Licensing of contributions

The project is MIT-licensed ([LICENSE](LICENSE)). By sending a contribution you agree that it is licensed under the
same terms (inbound = outbound). You must have the right to submit it: your own work, or third-party material
under an MIT-compatible licence that you name in the pull request (and in [NOTICE](NOTICE) when it is bundled or
adapted: fonts, icons, images, copied code). There is no CLA and no sign-off; plain commits are fine.

Do not submit code copied from or generated out of projects under GPL, AGPL or source-available licences, and no
images you are not allowed to publish under the MIT License.

## Personal data

The app handles health data: what people eat, their weight, their photos. The repository must contain none of it.

- Fixtures, tests, screenshots and examples use invented data: names like «Иван Иванов», `example.org` addresses,
  made-up diaries, and the project's own illustrations (`app/crates/hz-ui/assets/mock`) instead of photos.
- Never commit a real meal photo of a person, a receipt with a real store card or name, a Telegram id, a token or
  a key. Screenshots for issues and pull requests come from the mock (`hvatit --mock`, the gallery) or a test
  server, never from a real account.
- No personal value in logs: the server logs ids, never names, e-mail addresses, photos or meal texts.

## Development setup

**The server** (Go, the version in `go.mod`; Docker for PostgreSQL):

```bash
make dev-up            # PostgreSQL and MinIO from docker-compose.yml
make api               # foodbot api without login and without AI (HZ_AUTH=off, HZ_FAKE_AGENT=1)
make test-db           # go test ./... with a throwaway PostgreSQL
make proto             # gen/go from proto/ (buf; the plugins are pinned in go.mod)
```

**The app** (Rust, the toolchain in `app/rust-toolchain.toml`):

```bash
cd app
cargo run -p hz-desktop -- --mock                                  # the app on the design's mock data
cargo run -p hz-desktop -- --server http://localhost:9090          # against `make api`
cargo run -p hz-desktop --features e2e -- --gallery /tmp/screens   # every screen as a PNG
HZ_E2E=account cargo run -p hz-desktop --features e2e -- --e2e /tmp/e2e   # a scripted run on the mock
cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --all --check
```

**The phones:** `app/mobile/build-ios.sh sim` (Xcode 27, XcodeGen) and `app/mobile/build-android.sh` (JDK 17+, the
Android SDK with NDK 29, cargo-ndk); [app/mobile/BRIDGE.md](app/mobile/BRIDGE.md) is the contract between Rust and
the native code. **A server like a real one:** [deploy/compose](deploy/compose).

## What a pull request needs

- **Tests.** Go: stdlib `testing`, table tests, `httptest` fakes for every external API; database tests run
  against a real PostgreSQL when `FOODBOT_TEST_DATABASE_URL` is set (`make test-db`). Rust: unit tests next to the
  code in `hz-core` and `hz-ui`; a changed screen is checked in the gallery, light and dark.
- **Green checks**, as CI runs them: `gofmt`, `go mod tidy -diff`, `go vet ./...`, `go test -race ./...`;
  `buf lint`, `buf format --diff`, `buf breaking` against the base branch; `cargo fmt --all --check`,
  `cargo clippy --all-targets -- -D warnings`, `cargo test`; the Android debug builds when `app/mobile` changes.
- **Generated code committed.** After a change in `proto/`, run `make proto` and commit `gen/` in the same commit.
  A change the app can use bumps `apiRevision` in `internal/rpc/authsvc.go` (and `API_REVISION` in
  `app/crates/hz-core/src/lib.rs` when the app needs it).
- **The schema** is inline DDL in `internal/store/postgres` and migrates itself at start: only additive,
  idempotent statements (`ADD COLUMN IF NOT EXISTS`, `CREATE TABLE IF NOT EXISTS`); a server must be able to start
  on yesterday's database while yesterday's bot is still running.
- **Words.** The app and the server's pages speak Russian, in the voice of [DESIGN.md](docs/app/DESIGN.md) (short,
  friendly, honest about accuracy). If you do not write Russian, say so in the pull request and a maintainer will
  help. Code comments, commit messages and operator documentation are in English.
- **Docs.** A new environment variable goes into [configs/.env.example](configs/.env.example) and, when an
  operator should know it, into [deploy/compose/.env.example](deploy/compose/.env.example) and
  [docs/selfhost.md](docs/selfhost.md) with its English twin [docs/selfhost.en.md](docs/selfhost.en.md). A
  decision that changes how things work gets a line in the ADRs under `docs/app/`.
- **Privacy.** Anything that sends new data to the AI or anywhere outside the server is described on the privacy
  page (`internal/httpsite/templates/privacy.tmpl`) and in `docs/app/store/` in the same pull request.

## Commit messages

`<area>: <lower-case summary>`, where the area is the part of the repository (`api`, `capture`, `app`, `bot`,
`rpc`, `selfhost`, `docs`, …):

```
capture: keep the photo keys when the AI proposes in a later turn
```

The body says why the change is needed and what it does. One logical change per commit.

## Review

Maintainers review for correctness, privacy, the cost of keeping the change working and how it feels in the app.
Expect questions; a pull request may be closed if it does not fit the project's direction, and that is no
judgement on your work.

## Code of conduct

Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).
