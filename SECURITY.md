# Security policy

«Хватит жрать» holds people's food diaries, body weight, photos of their meals and data from Apple Health and
Health Connect. Security reports are taken seriously and handled before other work.

## Reporting a vulnerability

Report privately through **GitHub Security Advisories**: on the repository page open **Security → Report a
vulnerability** (or go to `/security/advisories/new` under the repository URL). Only the maintainers see the report.
English or Russian, as you prefer.

Please do **not** open a public issue, pull request or discussion for a vulnerability, and do not post details
elsewhere before a fix is released.

A useful report contains:

- the affected version or commit (the server's, the app's, or both), and the configuration that matters
  (`HZ_AUTH` mode, the reverse proxy, the AI provider, the storage backend, whether the Telegram bot runs);
- what an attacker needs (network position, an invite, an account on the server, an administrator's account, a
  crafted photo or receipt) and what they gain;
- steps to reproduce or a proof of concept, against a test server with test data only. Never send real people's
  diaries, photos, tokens or keys; if your own data was exposed, describe it instead of attaching it.

What to expect:

- an acknowledgement within 7 days;
- an assessment and a plan, or questions, within 30 days;
- a fix in a release of the server and, where needed, the app, a GitHub Security Advisory crediting you (unless
  you prefer not to be named), and a CVE where it applies. Please give us up to 90 days from the report before you
  disclose it; we agree on a date with you when a fix takes longer or is ready sooner. App store reviews can add
  days to a fix of the app.

This is a volunteer project: there is no bug bounty.

## Supported versions

Security fixes go to the default branch and into the next release; only the **latest release** of the server
(the image `ghcr.io/siriusfreak/hvatit-zhrat` or a build of the latest tag) and of the app is supported. Keep your
server up to date: the schema migrates itself at start ([docs/selfhost.md](docs/selfhost.md), section 8).

## Scope

The server is self-hosted: the project is responsible for the code in this repository and the images and apps
built from it, the operator of a server for everything around it:

- **TLS and the network.** The server speaks plain HTTP and gRPC behind a reverse proxy that terminates TLS
  (Caddy in `deploy/compose`). Who can reach it and how is the operator's choice; plain HTTP is meant for a home
  network only.
- **Sign-in.** With `HZ_AUTH=local`, the operator holds the invites and the sessions (`foodbot invite`,
  `foodbot sessions`); with `HZ_AUTH=oidc`, users, passwords and MFA live in the operator's identity provider. The
  server checks the access token's signature, issuer, audience, authorised party and expiry, but cannot make a weak
  provider setup safe. `HZ_AUTH=off` is for development on one machine and is out of scope.
- **Secrets.** Database passwords, AI keys, S3 keys and the Telegram token are the operator's to keep out of
  images, logs and version control.
- **Backups.** Database dumps and photo archives contain everything and need the same protection as the server.
- **Third-party services.** The AI provider, the speech-to-text service, Open Food Facts, Tavily, Telegram and the
  identity provider process data under their own terms; their security is out of scope.

In scope are, for example: authentication or authorisation bypasses (a person reading or changing another
person's diary, photos or drafts; an ordinary account doing what only an administrator may; a revoked or blocked
session still working), invite and session weaknesses, injection (SQL; prompt injection through a photo, a
receipt or a text that makes the AI write into someone else's diary or leak data), server-side request
forgery, cross-site scripting on the server's pages, the app trusting a server or a link it should not
(certificates, plain HTTP outside the home network, a join link that signs in by itself), photos or personal data
leaking into logs, and the app leaking tokens on the phone.

Out of scope are findings that need an already compromised server, database, identity provider or phone,
missing hardening of a third-party component the operator configures, denial of service by a signed-in person
against their own server, the accuracy of the AI's calorie estimates, and reports from automated scanners without
a demonstrated impact.
