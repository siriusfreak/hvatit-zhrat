#!/usr/bin/env bash
# The jq programs are in single quotes on purpose: $x there is jq's, not the shell's.
# shellcheck disable=SC2016
# Deploys «Хватит жрать» to a Coolify 4.x server through Coolify's API: the same stack as pasting
# docker-compose.yml into New resource → Docker Compose (docs/deploy-coolify.en.md, "Through the API").
# Needs bash (3.2 is enough), curl, jq and base64. Run with --help.
#
# Secrets never go on a command line: the token reaches curl as a header file in a private temporary
# directory, the values reach jq through the environment, and request bodies are files there too.

set -euo pipefail

usage() {
	cat <<'EOF'
usage: deploy-api.sh [options]

Creates the «Хватит жрать» stack (api, postgres) on a Coolify server, sets its variables (secrets locked),
optionally raises the proxy's read timeout, starts it and waits until it is healthy.

Required environment:
  COOLIFY_URL         Coolify itself, e.g. https://coolify.example.org or http://203.0.113.10:8000
  COOLIFY_TOKEN       an API token (Keys & Tokens → API Tokens, Resources: All resources in the team):
                      root, or read + read:sensitive + write + deploy + delete. Or COOLIFY_TOKEN_FILE,
                      a file holding it.
  DOMAIN              the server's public name, e.g. food.example.org (A/AAAA record → this server)

App settings come from --env-file (and from the environment only with --from-env, so that keys your
shell happens to export are not sent by accident). Every one of this list that is set is written to the
stack; the ones marked * are locked (hidden in Coolify for good). The rest keep the stack's defaults.
Without any AI key the api does not start: ANTHROPIC_API_KEY, or OPENAI_MODEL (+ its server), or
HZ_FAKE_AGENT=1 for a trial without AI.
  AI          LLM_PROVIDER ANTHROPIC_API_KEY* CLAUDE_MODEL CLAUDE_FAST_MODEL CLAUDE_VISION_MODEL
              CLAUDE_EFFORT OPENAI_BASE_URL OPENAI_API_KEY* OPENAI_MODEL OPENAI_FAST_MODEL
              OPENAI_VISION_MODEL OPENAI_VISION_BASE_URL OPENAI_PROVIDER_NAME OPENAI_SELF_HOSTED
              OPENAI_REASONING_EFFORT HZ_FAKE_AGENT MAX_TOOL_CALLS TAVILY_API_KEY* WHISPER_BASE_URL
              WHISPER_MODEL WHISPER_API_KEY* WHISPER_SELF_HOSTED WHISPER_LANGUAGE OFF_USER_AGENT
  Pages       INSTANCE_NAME SITE_OPERATOR_NAME SUPPORT_CONTACT DATA_LOCATION LOG_RETENTION
              BACKUP_RETENTION TRUSTED_PROXIES
  Photos      STORAGE_BACKEND S3_ENDPOINT S3_ACCESS_KEY* S3_SECRET_KEY* S3_BUCKET S3_REGION S3_USE_SSL
              S3_INSECURE_TLS
  Sign-in     HZ_AUTH OIDC_ISSUER OIDC_CLIENT_ID OIDC_AUDIENCE OIDC_ROLES_CLAIM OIDC_REQUIRE_AZP
              OIDC_APPROVE_ROLE OIDC_ADMIN_ROLE OIDC_JWKS_URL OIDC_SCOPES
  Telegram    TELEGRAM_TOKEN* TELEGRAM_ADMIN_USERS TELEGRAM_BOT_USERNAME (with --bot)
  Other       HVATIT_IMAGE (a repository, no tag) HVATIT_VERSION LOG_LEVEL DRAFT_WORKERS
              AUTO_DRAFTS_PER_DAY APPLE_TEAM_ID ANDROID_CERT_SHA256
              IOS_APP_URL ANDROID_APP_URL ANDROID_TESTERS_URL

Options:
  --env-file FILE         read the app settings from FILE (KEY=VALUE lines, # comments; not executed;
                          keep it chmod 600)
  --from-env              take the app settings from the environment too (they win over the file)
  --version TAG           the image tag to run (HVATIT_VERSION; default: the one in docker-compose.yml)
  --image REPOSITORY      another image repository (HVATIT_IMAGE), e.g. a fork's ghcr.io/<owner>/hvatit-zhrat
  --project NAME          the Coolify project, found by name or created (default: hvatit)
  --project-uuid UUID     an existing project instead
  --environment NAME      its environment, created when missing (default: production)
  --server-uuid UUID      the server (default: the only one; required when there are several)
  --destination-uuid UUID the Docker network of that server, when it has several
  --name NAME             the stack's name in Coolify (default: hvatit)
  --bot                   add the Telegram bot (bot.yml); needs TELEGRAM_TOKEN
  --cert-resolver R       certificate resolver of the api component: server (default: the server's,
                          Let's Encrypt), none (no ACME at all: tests, own certificates) or a name
  --proxy-timeout MODE    raise Traefik's read timeout of the https entrypoint (uploads over slow mobile
                          links are cut after 60 s otherwise): ask (default; asks on a terminal, skips
                          otherwise), yes, no. Restarting the proxy interrupts every site of the server
                          for up to 40 s.
  --read-timeout VALUE    the new read timeout (default: 300s)
  --no-start              create and configure only; deploy later in the UI
  --wait SECONDS          how long to wait for running:healthy (default: 600)
  --admin-invite FILE     after the start, make the first administrator's invite (HZ_AUTH=local) with a
                          one-off scheduled task and write its output to FILE (mode 600). The invite is a
                          credential and works for 1 hour: redeem it at once (Coolify keeps the task's
                          output in its database). Without this, the script tells how to do it.
  -h, --help              this text

Example:
  export COOLIFY_URL=https://coolify.example.org DOMAIN=food.example.org
  read -rs COOLIFY_TOKEN && export COOLIFY_TOKEN       # paste, Enter: not in the shell history
  install -m 600 /dev/null ~/hvatit.env && "${EDITOR:-vi}" ~/hvatit.env   # outside the checkout
      # ANTHROPIC_API_KEY=sk-ant-…
      # SITE_OPERATOR_NAME=Ivan Ivanov
      # SUPPORT_CONTACT=food@example.org
      # DATA_LOCATION=Germany
  ./deploy-api.sh --env-file ~/hvatit.env --admin-invite ~/hvatit-invite.txt
EOF
}

SECRET_KEYS="ANTHROPIC_API_KEY OPENAI_API_KEY TAVILY_API_KEY WHISPER_API_KEY S3_ACCESS_KEY S3_SECRET_KEY TELEGRAM_TOKEN"
PLAIN_KEYS="HVATIT_IMAGE HVATIT_VERSION HZ_AUTH OIDC_ISSUER OIDC_CLIENT_ID OIDC_AUDIENCE OIDC_ROLES_CLAIM
OIDC_REQUIRE_AZP OIDC_APPROVE_ROLE OIDC_ADMIN_ROLE LLM_PROVIDER CLAUDE_MODEL CLAUDE_FAST_MODEL CLAUDE_VISION_MODEL
CLAUDE_EFFORT OPENAI_BASE_URL OPENAI_MODEL OPENAI_FAST_MODEL OPENAI_VISION_MODEL OPENAI_VISION_BASE_URL
OPENAI_PROVIDER_NAME OPENAI_SELF_HOSTED OPENAI_REASONING_EFFORT HZ_FAKE_AGENT MAX_TOOL_CALLS OFF_USER_AGENT
WHISPER_BASE_URL WHISPER_MODEL WHISPER_SELF_HOSTED WHISPER_LANGUAGE OIDC_JWKS_URL OIDC_SCOPES TRUSTED_PROXIES
STORAGE_BACKEND S3_ENDPOINT S3_BUCKET S3_REGION S3_USE_SSL S3_INSECURE_TLS INSTANCE_NAME SITE_OPERATOR_NAME SUPPORT_CONTACT DATA_LOCATION
LOG_RETENTION BACKUP_RETENTION TELEGRAM_ADMIN_USERS TELEGRAM_BOT_USERNAME LOG_LEVEL DRAFT_WORKERS
AUTO_DRAFTS_PER_DAY APPLE_TEAM_ID ANDROID_CERT_SHA256 IOS_APP_URL ANDROID_APP_URL ANDROID_TESTERS_URL"
# shellcheck disable=SC2086 # word splitting of the key lists is the point
ALL_KEYS=$(printf '%s\n' $SECRET_KEYS $PLAIN_KEYS)

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
COMPOSE_FILE=$SCRIPT_DIR/docker-compose.yml
BOT_FILE=$SCRIPT_DIR/bot.yml

env_file=""
project_name=hvatit
project_uuid=""
environment=production
server_uuid=""
destination_uuid=""
service_name=hvatit
with_bot=0
cert_resolver=server
proxy_timeout=ask
read_timeout=300s
start=1
wait_seconds=600
invite_file=""
from_env=0
opt_version=""
opt_image=""

say() { printf '%s\n' "$*" >&2; }
die() {
	say "deploy-api.sh: $*"
	exit 1
}

need_arg() { [ $# -ge 2 ] && [ -n "$2" ] || die "$1 needs a value (see --help)"; }

while [ $# -gt 0 ]; do
	case $1 in
	-h | --help)
		usage
		exit 0
		;;
	--env-file) need_arg "$@"; env_file=$2; shift ;;
	--project) need_arg "$@"; project_name=$2; shift ;;
	--project-uuid) need_arg "$@"; project_uuid=$2; shift ;;
	--environment) need_arg "$@"; environment=$2; shift ;;
	--server-uuid) need_arg "$@"; server_uuid=$2; shift ;;
	--destination-uuid) need_arg "$@"; destination_uuid=$2; shift ;;
	--name) need_arg "$@"; service_name=$2; shift ;;
	--bot) with_bot=1 ;;
	--cert-resolver) need_arg "$@"; cert_resolver=$2; shift ;;
	--proxy-timeout) need_arg "$@"; proxy_timeout=$2; shift ;;
	--read-timeout) need_arg "$@"; read_timeout=$2; shift ;;
	--no-start) start=0 ;;
	--wait) need_arg "$@"; wait_seconds=$2; shift ;;
	--admin-invite) need_arg "$@"; invite_file=$2; shift ;;
	--from-env) from_env=1 ;;
	--version) need_arg "$@"; opt_version=$2; shift ;;
	--image) need_arg "$@"; opt_image=$2; shift ;;
	*) die "unknown option $1 (see --help)" ;;
	esac
	shift
done

for tool in curl jq base64; do
	command -v "$tool" >/dev/null 2>&1 || die "$tool is not installed"
done
case $proxy_timeout in ask | yes | no) ;; *) die "--proxy-timeout: ask, yes or no" ;; esac
case $wait_seconds in '' | *[!0-9]*) die "--wait: a number of seconds" ;; esac
rt_num=${read_timeout%?}
case $read_timeout in *s | *m | *h) ;; *) die "--read-timeout: a duration like 300s, 10m or 0s" ;; esac
case $rt_num in '' | *[!0-9]*) die "--read-timeout: a duration like 300s, 10m or 0s" ;; esac
case $cert_resolver in server | none) ;; *[!A-Za-z0-9_-]*) die "--cert-resolver: server, none or a resolver name (letters, digits, _ and -)" ;; esac

# The app settings: the environment's only with --from-env, then --env-file (the keys of the list only,
# without overriding the environment), then --version and --image. Nothing in the file is executed.
if [ $from_env = 0 ]; then
	for key in $ALL_KEYS; do
		unset "$key"
	done
fi
if [ -n "$env_file" ]; then
	[ -r "$env_file" ] || die "cannot read $env_file"
	while IFS= read -r line || [ -n "$line" ]; do
		line=${line%$'\r'}
		case $line in '' | '#'*) continue ;; esac
		line=${line#export }
		key=${line%%=*}
		[ "$key" != "$line" ] || die "$env_file: a line without KEY=VALUE"
		value=${line#*=}
		case $value in
		\"*\") value=${value#\"}; value=${value%\"} ;;
		\'*\') value=${value#\'}; value=${value%\'} ;;
		esac
		printf '%s\n' "$ALL_KEYS" | grep -Fqx -- "$key" || die "$env_file: $key is not a setting of this stack (see --help)"
		if [ -z "${!key:-}" ]; then
			export "$key=$value"
		fi
	done <"$env_file"
fi
if [ -n "$opt_version" ]; then
	case $opt_version in *[!A-Za-z0-9._-]*) die "--version: an image tag like 1.2.0" ;; esac
	export HVATIT_VERSION=$opt_version
fi
if [ -n "$opt_image" ]; then
	export HVATIT_IMAGE=$opt_image
fi
# Here HVATIT_IMAGE is a repository only (the stack appends :$HVATIT_VERSION), unlike deploy/compose, where it
# holds the tag too. Checked whatever it came from: --image, --env-file or --from-env.
if [ -n "${HVATIT_IMAGE:-}" ]; then
	case ${HVATIT_IMAGE##*/} in *:* | *@*) die "HVATIT_IMAGE: a repository without a tag (the tag is HVATIT_VERSION or --version)" ;; esac
	case $HVATIT_IMAGE in *[!A-Za-z0-9._/:-]*) die "HVATIT_IMAGE: a repository like ghcr.io/<owner>/hvatit-zhrat" ;; esac
fi
if [ -n "${HVATIT_VERSION:-}" ]; then
	case $HVATIT_VERSION in *[!A-Za-z0-9._-]*) die "HVATIT_VERSION: an image tag like 1.2.0" ;; esac
fi

[ -n "${COOLIFY_URL:-}" ] || die "set COOLIFY_URL (see --help)"
[ -n "${DOMAIN:-}" ] || die "set DOMAIN, e.g. food.example.org"
if [ -z "${COOLIFY_TOKEN:-}" ] && [ -n "${COOLIFY_TOKEN_FILE:-}" ]; then
	[ -r "$COOLIFY_TOKEN_FILE" ] || die "cannot read COOLIFY_TOKEN_FILE"
	COOLIFY_TOKEN=$(tr -d '\r\n' <"$COOLIFY_TOKEN_FILE")
fi
[ -n "${COOLIFY_TOKEN:-}" ] || die "set COOLIFY_TOKEN or COOLIFY_TOKEN_FILE (see --help)"
case $COOLIFY_TOKEN in *[[:space:]]*) die "COOLIFY_TOKEN contains white space" ;; esac

domain=${DOMAIN#https://}
domain=${domain#http://}
domain=${domain%/}
case $domain in '' | *[!A-Za-z0-9.-]*) die "DOMAIN: a host name like food.example.org, no path or port" ;; esac

base=${COOLIFY_URL%/}
base=${base%/api/v1}
API=$base/api/v1
case $base in
https://*) ;;
http://localhost | http://localhost[:/]* | http://127.[0-9]* | http://\[::1\]* | http://10.[0-9]* | http://192.168.[0-9]* | \
	http://172.1[6-9].[0-9]* | http://172.2[0-9].[0-9]* | http://172.3[01].[0-9]*) ;;
http://*) say "warning: $base is plain HTTP: the token crosses the network unencrypted" ;;
*) die "COOLIFY_URL: http(s)://…" ;;
esac

if [ $with_bot = 1 ] && [ -z "${TELEGRAM_TOKEN:-}" ]; then
	die "--bot needs TELEGRAM_TOKEN"
fi
if [ -n "$invite_file" ]; then
	case ${HZ_AUTH:-local} in local) ;; *) die "--admin-invite works with HZ_AUTH=local only" ;; esac
	[ $start = 1 ] || die "--admin-invite needs the stack started (drop --no-start)"
fi
if [ -z "${ANTHROPIC_API_KEY:-}" ] && [ -z "${OPENAI_MODEL:-}" ] && [ -z "${HZ_FAKE_AGENT:-}" ]; then
	say "warning: no AI is configured (ANTHROPIC_API_KEY, or OPENAI_MODEL with its server, or HZ_FAKE_AGENT=1"
	say "         for a trial): the api will not start until one is set under Environment Variables."
fi

umask 077
TMP=$(mktemp -d "${TMPDIR:-/tmp}/hvatit-coolify.XXXXXX")
trap 'rm -rf "$TMP"' EXIT
printf 'Authorization: Bearer %s\n' "$COOLIFY_TOKEN" >"$TMP/auth"
unset COOLIFY_TOKEN

# api METHOD PATH [BODY_FILE]: the response body on stdout; on HTTP >= 400 Coolify's message on stderr
# (only .message and the names of failing fields, never values) and status 1.
api() {
	local method=$1 path=$2 body=${3:-} code
	local args=(-sS -X "$method" -H "@$TMP/auth" -H 'Accept: application/json' -o "$TMP/resp" -w '%{http_code}')
	if [ -n "$body" ]; then
		args+=(-H 'Content-Type: application/json' --data-binary "@$body")
	fi
	code=$(curl "${args[@]}" "$API$path") || {
		say "cannot reach $API$path"
		return 1
	}
	if [ "$code" -ge 400 ]; then
		say "$method $path: HTTP $code: $(jq -r '[.message // empty, ((.errors // {}) | keys? | join(", "))] | map(select(. != "")) | join(" — ")' "$TMP/resp" 2>/dev/null | head -c 800)"
		return 1
	fi
	cat "$TMP/resp"
}

# json FILE JQ_PROGRAM [jq args…]: writes a request body.
json() {
	local file=$1
	shift
	jq -n "$@" >"$file"
}

# b64 IN OUT: base64 of IN on one line (GNU and macOS base64 alike), into OUT.
b64() { base64 <"$1" | tr -d '\n' >"$2"; }

say "Coolify $(api GET /version | tr -d '"') at $base"

# --- server -------------------------------------------------------------------------------------------
if [ -z "$server_uuid" ]; then
	api GET /servers >"$TMP/servers.json"
	n=$(jq 'length' "$TMP/servers.json")
	if [ "$n" = 1 ]; then
		server_uuid=$(jq -r '.[0].uuid' "$TMP/servers.json")
	else
		say "This Coolify has $n servers; pick one with --server-uuid:"
		jq -r '.[] | "  \(.uuid)  \(.name)  \(.ip)"' "$TMP/servers.json" >&2
		exit 1
	fi
fi
say "Server:       $server_uuid"

# --- project and environment --------------------------------------------------------------------------
if [ -z "$project_uuid" ]; then
	api GET /projects >"$TMP/projects.json"
	project_uuid=$(jq -r --arg n "$project_name" '[.[] | select(.name == $n)] | if length > 1 then "many" else (.[0].uuid // "") end' "$TMP/projects.json")
	[ "$project_uuid" != many ] || die "several projects are called $project_name: pass --project-uuid"
	if [ -z "$project_uuid" ]; then
		json "$TMP/body" '{name: $n, description: "Хватит жрать"}' --arg n "$project_name"
		project_uuid=$(api POST /projects "$TMP/body" | jq -r '.uuid')
		say "Project:      $project_name ($project_uuid), created"
	else
		say "Project:      $project_name ($project_uuid)"
	fi
else
	say "Project:      $project_uuid"
fi
if ! api GET "/projects/$project_uuid/environments" | jq -e --arg n "$environment" 'any(.[]; .name == $n)' >/dev/null; then
	json "$TMP/body" '{name: $n}' --arg n "$environment"
	api POST "/projects/$project_uuid/environments" "$TMP/body" >/dev/null
	say "Environment:  $environment, created"
else
	say "Environment:  $environment"
fi

# --- the stack ----------------------------------------------------------------------------------------
if api GET /services | jq -e --arg n "$service_name" 'any(.[]; .name == $n)' >/dev/null; then
	die "a service called $service_name exists already: pick another with --name, or delete it in Coolify"
fi

# The gRPC router's rule gets this stack's Host, so the app's API answers on this name only and not on every
# other site of the server. The domain is a plain host name (checked above), safe in a sed replacement.
sed "s|rule=PathPrefix(\`/hvatit.v1.\`)|rule=Host(\`$domain\`) \&\& PathPrefix(\`/hvatit.v1.\`)|" "$COMPOSE_FILE" >"$TMP/compose.yml"
grep -Fq "rule=Host(\`$domain\`) && PathPrefix(" "$TMP/compose.yml" || die "docker-compose.yml: the gRPC rule line was not found"
if [ $with_bot = 1 ]; then
	# docker-compose.yml keeps `services` its only section, so the bot's block goes at the end.
	printf '\n' >>"$TMP/compose.yml"
	cat "$BOT_FILE" >>"$TMP/compose.yml"
fi

b64 "$TMP/compose.yml" "$TMP/compose.b64"
# Coolify refuses a colon (and most punctuation) in descriptions: HTTP 422 "description".
json "$TMP/body" '{
	project_uuid: $p, server_uuid: $s, environment_name: $e, name: $n,
	description: "Хватит жрать, the food diary server",
	docker_compose_raw: $c,
	urls: [{name: "api", url: ("https://" + $d + ":8080")}],
	instant_deploy: false,
	is_container_label_escape_enabled: true
} + (if $dst != "" then {destination_uuid: $dst} else {} end)' \
	--arg p "$project_uuid" --arg s "$server_uuid" --arg e "$environment" --arg n "$service_name" \
	--arg d "$domain" --arg dst "$destination_uuid" --rawfile c "$TMP/compose.b64"
service_uuid=$(api POST /services "$TMP/body" | jq -r '.uuid')
[ -n "$service_uuid" ] && [ "$service_uuid" != null ] || die "Coolify returned no service uuid"
say "Stack:        $service_name ($service_uuid), domain https://$domain"

if [ "$cert_resolver" != server ]; then
	app_uuid=$(api GET "/services/$service_uuid/applications" | jq -r '.[] | select(.name == "api") | .uuid')
	[ -n "$app_uuid" ] || die "the stack has no api component"
	json "$TMP/body" '{traefik_certificate_resolver: $r}' --arg r "$cert_resolver"
	api PATCH "/services/$service_uuid/applications/$app_uuid" "$TMP/body" >/dev/null
	say "Certificates: resolver $cert_resolver"
fi

# --- variables ----------------------------------------------------------------------------------------
# Values come from the environment ($ENV in jq), never from jq's arguments.
: >"$TMP/envs.jsonl"
set_keys=""
for key in $ALL_KEYS; do
	[ -n "${!key:-}" ] || continue
	export "${key?}"
	secret=false
	case " $SECRET_KEYS " in *" $key "*) secret=true ;; esac
	jq -nc --arg k "$key" --argjson s "$secret" '{key: $k, value: $ENV[$k], is_literal: true, is_multiline: false, is_shown_once: $s}' >>"$TMP/envs.jsonl"
	set_keys="$set_keys $key"
done
if [ -n "$set_keys" ]; then
	jq -s '{data: .}' "$TMP/envs.jsonl" >"$TMP/body"
	api PATCH "/services/$service_uuid/envs/bulk" "$TMP/body" >/dev/null
	say "Variables:   $set_keys"
fi
rm -f "$TMP/envs.jsonl" "$TMP/body"

# --- the proxy's read timeout -------------------------------------------------------------------------
raise_timeout() {
	api GET "/servers/$server_uuid/proxy" >"$TMP/proxy.json"
	if [ "$(jq -r '.proxy_type // "" | ascii_upcase' "$TMP/proxy.json")" != TRAEFIK ]; then
		say "Proxy:        not Traefik, its timeout is left alone (docs/deploy-coolify.en.md)"
		return 0
	fi
	jq -r '.configuration // ""' "$TMP/proxy.json" >"$TMP/proxy.yml"
	if [ ! -s "$TMP/proxy.yml" ]; then
		say "Proxy:        Coolify has not stored its configuration yet (or the token lacks read:sensitive)."
		say "              Open Servers → <server> → Proxy → Configuration once, or add the flag there by hand."
		return 0
	fi
	if grep -q 'entrypoints.https.transport.respondingTimeouts.readTimeout' "$TMP/proxy.yml"; then
		say "Proxy:        has a read timeout of its own already: $(grep -o 'entrypoints.https.transport.respondingTimeouts.readTimeout=[^'\''" ]*' "$TMP/proxy.yml" | head -1)"
		return 0
	fi
	if ! grep -q -- '--entrypoints.https.address=' "$TMP/proxy.yml"; then
		say "Proxy:        no https entrypoint in its configuration; add the flag by hand"
		return 0
	fi
	awk -v flag="--entrypoints.https.transport.respondingTimeouts.readTimeout=$read_timeout" '
		{ print }
		/--entrypoints\.https\.address=/ && !done {
			match($0, /^[ \t]*-/)
			printf "%s '\''%s'\''\n", substr($0, 1, RLENGTH), flag
			done = 1
		}' "$TMP/proxy.yml" >"$TMP/proxy.new.yml"
	if [ "$proxy_timeout" = ask ]; then
		if [ ! -t 0 ]; then
			say "Proxy:        read timeout left at 60 s (not a terminal; --proxy-timeout yes to change it)"
			return 0
		fi
		printf 'Raise the proxy read timeout to %s and restart the proxy now? Every site on this server is down for up to 40 s. [y/N] ' "$read_timeout" >&2
		read -r answer
		case $answer in y | Y | yes | YES) ;; *)
			say "Proxy:        left alone; later: Servers → <server> → Proxy → Configuration"
			return 0
			;;
		esac
	fi
	b64 "$TMP/proxy.new.yml" "$TMP/proxy.b64"
	json "$TMP/body" '{configuration: $c}' --rawfile c "$TMP/proxy.b64"
	api PUT "/servers/$server_uuid/proxy/configuration" "$TMP/body" >/dev/null
	api POST "/servers/$server_uuid/proxy/restart" >/dev/null
	say "Proxy:        read timeout $read_timeout, restarting"
	for _ in $(seq 1 36); do
		sleep 5
		if [ "$(api GET "/servers/$server_uuid/proxy" | jq -r '.status // ""')" = running ]; then
			say "Proxy:        running"
			return 0
		fi
	done
	say "Proxy:        not running after 3 minutes; check Servers → <server> → Proxy → Logs"
}
if [ "$proxy_timeout" != no ]; then
	raise_timeout
fi

# --- start --------------------------------------------------------------------------------------------
if [ $start = 0 ]; then
	say ""
	say "Created, not started. Coolify: Projects → $project_name → $environment → $service_name → Deploy."
	exit 0
fi
api POST "/services/$service_uuid/start" >/dev/null
say "Starting (images are pulled first)…"
want=running:healthy
[ $with_bot = 0 ] || want=running:unknown # the bot has no health check, so the stack reports unknown
started_at=$(date +%s)
deadline=$((started_at + wait_seconds))
stall=120 # no container after this long: Coolify's deployment has most likely failed
last=""
while :; do
	status=$(api GET "/services/$service_uuid" | jq -r '.status // ""')
	if [ "$status" != "$last" ]; then
		say "  status: ${status:-?}"
		last=$status
	fi
	if [ "$status" = running:healthy ] || [ "$status" = "$want" ]; then
		break
	fi
	case $status in '' | exited*)
		if [ "$(date +%s)" -ge $((started_at + stall)) ]; then
			say "Coolify has not started the stack after $stall s. Open Projects → $project_name → $environment →"
			say "$service_name → the last deployment's log: an image that cannot be pulled (HVATIT_VERSION a real tag?),"
			say "a missing variable. Fix it and press Deploy, then make the invite as in section 7 of the guide;"
			say "or delete the stack (section 18) and run this script again."
			exit 1
		fi
		;;
	esac
	if [ "$(date +%s)" -ge "$deadline" ]; then
		say "Not healthy after $wait_seconds s. The stack's Runtime Logs in Coolify say why (a missing AI key,"
		say "OIDC_ISSUER with HZ_AUTH=oidc, a database error)."
		exit 1
	fi
	sleep 5
done
say "Running:      https://$domain (pages), the app's gRPC on the same name"

# --- the first administrator --------------------------------------------------------------------------
if [ -n "$invite_file" ]; then
	json "$TMP/body" '{name: "first-admin-invite", command: "foodbot invite --admin --ttl 1h", frequency: "0 0 1 1 *", container: "api", use_shell: false, enabled: false, timeout: 120}'
	task_uuid=$(api POST "/services/$service_uuid/scheduled-tasks" "$TMP/body" | jq -r '.uuid')
	api POST "/services/$service_uuid/scheduled-tasks/$task_uuid/execute" >/dev/null
	result=""
	for _ in $(seq 1 36); do
		sleep 5
		api GET "/services/$service_uuid/scheduled-tasks/$task_uuid/executions" >"$TMP/exec.json"
		result=$(jq -r '.[0].status // ""' "$TMP/exec.json")
		[ "$result" = success ] || [ "$result" = failed ] && break
	done
	: >"$invite_file"
	chmod 600 "$invite_file"
	jq -r '.[0].message // ""' "$TMP/exec.json" >"$invite_file"
	rm -f "$TMP/exec.json"
	if ! api DELETE "/services/$service_uuid/scheduled-tasks/$task_uuid" >/dev/null; then
		say "WARNING: the scheduled task first-admin-invite is still there and its output holds the admin invite."
		say "Delete it now: Coolify → the stack → Scheduled Tasks → first-admin-invite → Delete (the token lacks 'delete')."
	fi
	if [ "$result" != success ]; then
		die "the invite task ended with '${result:-no result}'; its output is in $invite_file"
	fi
	say "The first administrator's invite is in $invite_file (readable by you only). Redeem it now in the app:"
	say "the login screen → Сменить → Свой сервер → https://$domain → Проверить → Подключиться → Войти по приглашению."
	say "The code works once and for 1 hour. Coolify keeps a copy of the task's output in its own database even"
	say "after the task is deleted: redeem the code now (a redeemed code is spent), or revoke it in the app"
	say "(Люди → Отозвать)."
else
	say ""
	say "The first administrator: Coolify → the stack → Terminal → container api → foodbot invite --admin"
	say "Then the app: Сменить → Свой сервер → https://$domain → Проверить → Подключиться → Войти по приглашению."
fi
