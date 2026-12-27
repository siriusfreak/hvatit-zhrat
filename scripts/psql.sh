#!/usr/bin/env bash
# Quick local psql shortcut. Reads DATABASE_URL from env or .env in repo root.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -z "${DATABASE_URL:-}" && -f .env ]]; then
  set -o allexport
  source .env
  set +o allexport
fi
exec psql "${DATABASE_URL:?DATABASE_URL is not set}"
