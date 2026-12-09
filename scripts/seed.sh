#!/usr/bin/env bash
# Seed a deterministic local demo: one tenant-owned API, two routes, one
# developer, one API key, one subscription — then publish the config.
#
#   ./scripts/seed.sh
#
# Prints the issued API key once; store it if you want to reuse it.

set -euo pipefail

CP="${CP_URL:-http://localhost:${CP_PORT:-8081}}"
DP="${DP_URL:-http://localhost:${DP_PORT:-8080}}"

say() { printf '\033[36m%s\033[0m\n' "$*"; }

json_get() {
  local json="$1" key="${2##*.}"
  if command -v jq >/dev/null 2>&1; then
    printf '%s' "$json" | jq -r ".$key // empty"
  else
    printf '%s' "$json" | sed -n "s/.*\"$key\"[[:space:]]*:[[:space:]]*\"\{0,1\}\([^\",}]*\)\"\{0,1\}.*/\1/p" | head -1
  fi
}

wait_healthy() {
  say "waiting for $1…"
  for _ in $(seq 1 120); do
    if [[ "$(curl -s -o /dev/null -w '%{http_code}' --max-time 2 "$2")" == "200" ]]; then
      return 0
    fi
    sleep 1
  done
  echo "timed out waiting for $1" >&2
  exit 1
}

wait_healthy "control plane" "$CP/healthz"
wait_healthy "data plane" "$DP/healthz"

STAMP="$(date +%s)"
say "creating API…"
API_JSON="$(curl -s -X POST "$CP/api/v1/apis" -H 'content-type: application/json' -d "{
  \"name\": \"Payments API\",
  \"slug\": \"payments-$STAMP\",
  \"base_path\": \"/v1/payments\",
  \"version\": \"v1\",
  \"description\": \"Reference payments API used by the local demo.\"
}")"
API_ID="$(json_get "$API_JSON" '.id')"
echo "  api_id=$API_ID"

curl -s -o /dev/null -X PATCH "$CP/api/v1/apis/$API_ID" -H 'content-type: application/json' -d '{"status":"published"}'
say "  marked published"

say "creating routes…"
curl -s -o /dev/null -X POST "$CP/api/v1/apis/$API_ID/routes" -H 'content-type: application/json' -d '{
  "path_pattern": "/charges",
  "methods": ["GET", "POST"],
  "upstream_urls": ["http://mock-upstream-1:9001", "http://mock-upstream-2:9002"],
  "lb_algorithm": "round_robin",
  "policy": {
    "auth_mode": "api_key",
    "requests_per_minute": 120,
    "burst": 10,
    "fail_closed": true,
    "cache_enabled": true,
    "cache_ttl_seconds": 30,
    "circuit_breaker_enabled": true,
    "cb_failure_threshold": 5,
    "cb_cooldown_seconds": 10,
    "request_set_headers": { "x-fluxgate-client": "demo" },
    "ip_allowlist": [],
    "ip_denylist": []
  }
}'

curl -s -o /dev/null -X POST "$CP/api/v1/apis/$API_ID/routes" -H 'content-type: application/json' -d '{
  "path_pattern": "/public/status",
  "methods": ["GET"],
  "upstream_urls": ["http://mock-upstream-2:9002"],
  "lb_algorithm": "least_conn",
  "policy": { "auth_mode": "none", "requests_per_minute": 0 }
}'
say "  routes created"

say "registering developer…"
DEV_JSON="$(curl -s -X POST "$CP/api/v1/developers" -H 'content-type: application/json' -d "{
  \"email\": \"demo-$STAMP@example.com\",
  \"name\": \"Demo Developer\"
}")"
DEV_ID="$(json_get "$DEV_JSON" '.id')"
echo "  developer_id=$DEV_ID"

curl -s -o /dev/null -X POST "$CP/api/v1/subscriptions" -H 'content-type: application/json' -d "{
  \"developer_id\": \"$DEV_ID\", \"api_id\": \"$API_ID\", \"plan\": \"growth\"
}"

say "issuing API key…"
KEY_JSON="$(curl -s -X POST "$CP/api/v1/keys" -H 'content-type: application/json' -d "{
  \"developer_id\": \"$DEV_ID\", \"api_id\": \"$API_ID\", \"name\": \"demo\",
  \"scopes\": [\"read\", \"write\"], \"rate_limit_rpm\": 120
}")"
RAW_KEY="$(json_get "$KEY_JSON" '.key')"

say "publishing configuration…"
curl -s -X POST "$CP/api/v1/config/publish" | head -c 400; echo

cat <<EOF

$(say "Seed complete.")
  API      : $API_ID
  Route    : /v1/payments/charges   (GET, POST)
  Public   : /v1/payments/public/status
  Key      : ${RAW_KEY:-<not issued>}
  Warning  : key shown once — copy it now.

Try it:
  curl -s $DP/v1/payments/charges \\
       -H "x-api-key: ${RAW_KEY}" | head -c 400
  curl -s $DP/v1/payments/public/status | head -c 200
EOF
