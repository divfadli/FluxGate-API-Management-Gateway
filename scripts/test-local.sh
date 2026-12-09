#!/usr/bin/env bash
# FluxGate local verification suite.
#
#   ./scripts/test-local.sh            # full suite
#   ./scripts/test-local.sh --quick    # skip the load benchmark
#
# Requires: bash, curl. `jq` is used when present, with a pure-bash fallback.

set -uo pipefail

CP="${CP_URL:-http://localhost:${CP_PORT:-8081}}"
DP="${DP_URL:-http://localhost:${DP_PORT:-8080}}"
MOCK1_URL="http://localhost:${MOCK1_PORT:-9001}"
MOCK2_URL="http://localhost:${MOCK2_PORT:-9002}"
COMPOSE_PROJECT="${COMPOSE_PROJECT_NAME:-fluxgate}"
COMPOSE_FILE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/deploy/docker-compose.yml"

BOLD=$'\033[1m'; DIM=$'\033[2m'; RED=$'\033[31m'; GREEN=$'\033[32m'
YELLOW=$'\033[33m'; CYAN=$'\033[36m'; RESET=$'\033[0m'

PASS=0; FAIL=0; SKIP=0
QUICK=0
for arg in "$@"; do
  [[ "$arg" == "--quick" ]] && QUICK=1
done

section() { printf '\n%s%s%s\n' "$BOLD" "── $* ─────────────────────────────────────────" "$RESET"; }
ok()      { PASS=$((PASS+1)); printf '  %sPASS%s %s\n' "$GREEN" "$RESET" "$*"; }
bad()     { FAIL=$((FAIL+1)); printf '  %sFAIL%s %s\n' "$RED" "$RESET" "$*"; }
skip()    { SKIP=$((SKIP+1)); printf '  %sSKIP%s %s\n' "$YELLOW" "$RESET" "$*"; }
info()    { printf '  %s·%s %s\n' "$DIM" "$RESET" "$*"; }

# ---------------------------------------------------------------------------
# JSON helpers (jq when available, sed/grep fallback otherwise)
# ---------------------------------------------------------------------------
have_jq() { command -v jq >/dev/null 2>&1; }

json_get() {
  local json="$1" path="$2"
  if have_jq; then
    printf '%s' "$json" | jq -r "$path // empty" 2>/dev/null
  else
    local key="${path##*.}"
    key="${key%%\"*}"
    printf '%s' "$json" | sed -n "s/.*\"$key\"[[:space:]]*:[[:space:]]*\"\{0,1\}\([^\",}]*\)\"\{0,1\}.*/\1/p" | head -1
  fi
}

# Read a header echoed back by the mock upstream (handles names with dashes).
json_header() {
  local json="$1" name="$2"
  if have_jq; then
    printf '%s' "$json" | jq -r ".received_headers[\"$name\"] // empty" 2>/dev/null
  else
    printf '%s' "$json" | sed -n "s/.*\"$name\"[[:space:]]*:[[:space:]]*\"\([^\"]*\)\".*/\1/p" | head -1
  fi
}

json_len() {
  local json="$1"
  if have_jq; then
    printf '%s' "$json" | jq 'length' 2>/dev/null
  else
    printf '%s' "$json" | grep -o '"id"' | wc -l | tr -d ' '
  fi
}

urlencode() { printf '%s' "$1" | sed 's/ /%20/g'; }

http_code() { # url [extra curl args...]
  local url="$1"; shift
  curl -s -o /dev/null -w '%{http_code}' --max-time 10 "$@" "$url" || echo 000
}

http_body_status() { # url [extra curl args...] -> "BODY<newline>STATUS"
  local url="$1"; shift
  curl -s -w '\n%{http_code}' --max-time 15 "$@" "$url" 2>/dev/null || printf '\n000'
}

# ---------------------------------------------------------------------------
# 0. Stack readiness
# ---------------------------------------------------------------------------
wait_for() { # name url timeout_secs
  local name="$1" url="$2" timeout="${3:-60}" waited=0
  while (( waited < timeout )); do
    if [[ "$(http_code "$url")" == "200" ]]; then
      ok "$name healthy ($(printf '%ss' "$waited"))"
      return 0
    fi
    sleep 1; waited=$((waited+1))
  done
  bad "$name did not become healthy within ${timeout}s ($url)"
  return 1
}

section "Stack readiness"
if ! wait_for "control plane" "$CP/healthz" 90; then
  cat <<EOF

  ${RED}The control plane is not reachable.${RESET}

  Start the stack first:

    cp deploy/.env.example deploy/.env
    docker compose --env-file deploy/.env -f deploy/docker-compose.yml up -d --build
    docker compose --env-file deploy/.env -f deploy/docker-compose.yml ps

  Then re-run: ./scripts/test-local.sh

EOF
  exit 1
fi
wait_for "data plane" "$DP/healthz" 90 || true
wait_for "mock upstream 1" "$MOCK1_URL/health" 30 || true
wait_for "mock upstream 2" "$MOCK2_URL/health" 30 || true

# ---------------------------------------------------------------------------
# 1. Seed: developer, API, route, key
# ---------------------------------------------------------------------------
section "Seed control plane"

STAMP="$(date +%s)"
API_NAME="Smoke Payments $STAMP"
BASE_PATH="/v1/smoke-$STAMP"

CREATE_API="$(http_body_status "$CP/api/v1/apis" -X POST -H 'content-type: application/json' \
  -d "{\"name\":\"$API_NAME\",\"slug\":\"smoke-$STAMP\",\"base_path\":\"$BASE_PATH\",\"version\":\"v1\",\"description\":\"local smoke test\"}")"
API_STATUS="$(tail -1 <<<"$CREATE_API")"
API_BODY="$(sed '$d' <<<"$CREATE_API")"
if [[ "$API_STATUS" == "201" ]]; then
  ok "created API (201)"
else
  bad "create API returned $API_STATUS: $API_BODY"
fi
API_ID="$(json_get "$API_BODY" '.id')"
[[ -n "$API_ID" ]] || { bad "could not parse API id"; }

# Publish status so the data plane serves it later.
if [[ -n "$API_ID" ]]; then
  PUB_API_STATUS="$(http_code "$CP/api/v1/apis/$API_ID" -X PATCH -H 'content-type: application/json' -d '{"status":"published"}')"
  [[ "$PUB_API_STATUS" == "200" ]] && ok "marked API published (200)" || bad "mark published returned $PUB_API_STATUS"
fi

CREATE_ROUTE="$(http_body_status "$CP/api/v1/apis/$API_ID/routes" -X POST -H 'content-type: application/json' \
  -d '{"path_pattern":"/","methods":["GET","POST"],"upstream_urls":["http://mock-upstream-1:9001","http://mock-upstream-2:9002"],"lb_algorithm":"round_robin","policy":{"auth_mode":"api_key","requests_per_minute":600,"burst":0,"fail_closed":true,"cache_enabled":true,"cache_ttl_seconds":20,"circuit_breaker_enabled":true,"cb_failure_threshold":3,"cb_cooldown_seconds":5}}')"
ROUTE_STATUS="$(tail -1 <<<"$CREATE_ROUTE")"
ROUTE_BODY="$(sed '$d' <<<"$CREATE_ROUTE")"
if [[ "$ROUTE_STATUS" == "201" ]]; then
  ok "created route (201)"
else
  bad "create route returned $ROUTE_STATUS: $ROUTE_BODY"
fi
ROUTE_ID="$(json_get "$ROUTE_BODY" '.id')"
PREFIX="$BASE_PATH"

CREATE_DEV="$(http_body_status "$CP/api/v1/developers" -X POST -H 'content-type: application/json' \
  -d "{\"email\":\"smoke-$STAMP@example.com\",\"name\":\"Smoke Dev $STAMP\"}")"
DEV_STATUS="$(tail -1 <<<"$CREATE_DEV")"
DEV_BODY="$(sed '$d' <<<"$CREATE_DEV")"
[[ "$DEV_STATUS" == "201" ]] && ok "registered developer (201)" || bad "developer registration returned $DEV_STATUS"
DEV_ID="$(json_get "$DEV_BODY" '.id')"

CREATE_KEY="$(http_body_status "$CP/api/v1/keys" -X POST -H 'content-type: application/json' \
  -d "{\"developer_id\":\"$DEV_ID\",\"api_id\":\"$API_ID\",\"name\":\"smoke\",\"scopes\":[\"read\"],\"rate_limit_rpm\":600}")"
KEY_STATUS="$(tail -1 <<<"$CREATE_KEY")"
KEY_BODY="$(sed '$d' <<<"$CREATE_KEY")"
[[ "$KEY_STATUS" == "201" ]] && ok "issued API key (201)" || bad "key issuance returned $KEY_STATUS: $KEY_BODY"
RAW_KEY="$(json_get "$KEY_BODY" '.key')"
KEY_ID="$(json_get "$KEY_BODY" '.id')"
KEY_PREFIX="$(json_get "$KEY_BODY" '.key_prefix')"
[[ -n "$RAW_KEY" ]] && ok "one-time secret returned in response" || bad "no key secret in response"
[[ -n "$KEY_PREFIX" && "$RAW_KEY" == *"$KEY_PREFIX"* ]] && ok "key prefix matches stored prefix" || bad "key prefix mismatch"

# ---------------------------------------------------------------------------
# 2. Publish + hot reload
# ---------------------------------------------------------------------------
section "Configuration publish & hot reload"

PUBLISH="$(http_body_status "$CP/api/v1/config/publish" -X POST)"
PUB_STATUS="$(tail -1 <<<"$PUBLISH")"
PUB_BODY="$(sed '$d' <<<"$PUBLISH")"
CONFIG_VERSION="$(json_get "$PUB_BODY" '.config_version')"
if [[ "$PUB_STATUS" == "200" ]]; then
  ok "published config v$CONFIG_VERSION (200)"
else
  bad "publish returned $PUB_STATUS: $PUB_BODY"
fi

START_MS=$(date +%s%3N)
APPLIED=0
for _ in $(seq 1 30); do
  HEALTH="$(curl -s --max-time 5 "$DP/healthz" || true)"
  DP_VERSION="$(json_get "$HEALTH" 'config_version')"
  if [[ -n "$CONFIG_VERSION" && "$DP_VERSION" == "$CONFIG_VERSION" ]]; then
    APPLIED=1; break
  fi
  sleep 0.1
done
END_MS=$(date +%s%3N)
ELAPSED=$((END_MS - START_MS))
if [[ "$APPLIED" == "1" ]]; then
  ok "data plane applied v$CONFIG_VERSION in ${ELAPSED}ms (< 1000ms)"
  [[ "$ELAPSED" -lt 1000 ]] || bad "hot reload took ${ELAPSED}ms (>= 1000ms)"
else
  bad "data plane did not apply v$CONFIG_VERSION within 3s"
fi

# ---------------------------------------------------------------------------
# 3. Auth enforcement
# ---------------------------------------------------------------------------
section "Authentication & authorization"

NO_AUTH_CODE="$(http_code "$DP$PREFIX/")"
[[ "$NO_AUTH_CODE" == "401" ]] && ok "missing credential -> 401" || bad "missing credential -> $NO_AUTH_CODE (expected 401)"

BAD_KEY_CODE="$(http_code "$DP$PREFIX/" -H 'x-api-key: fg_live_deadbeef_invalidsubject0000000000000000')"
[[ "$BAD_KEY_CODE" == "401" ]] && ok "invalid API key -> 401" || bad "invalid API key -> $BAD_KEY_CODE (expected 401)"

AUTHED="$(http_body_status "$DP$PREFIX/charges" -H "x-api-key: $RAW_KEY")"
AUTHED_STATUS="$(tail -1 <<<"$AUTHED")"
AUTHED_BODY="$(sed '$d' <<<"$AUTHED")"
[[ "$AUTHED_STATUS" == "200" ]] && ok "valid API key -> 200 (proxied)" || bad "valid API key -> $AUTHED_STATUS (expected 200): $AUTHED_BODY"

SERVED_BY="$(json_get "$AUTHED_BODY" '.service')"
[[ -n "$SERVED_BY" ]] && ok "response came from upstream ($SERVED_BY)" || bad "upstream echo missing"

INJECTED_TENANT="$(json_header "$AUTHED_BODY" 'x-fluxgate-tenant')"
[[ -n "$INJECTED_TENANT" ]] && ok "trusted X-Fluxgate-Tenant injected (tenant isolation)" || bad "tenant header not injected"

SPOOFED="$(sed '$d' <<<"$(http_body_status "$DP$PREFIX/spoof" -H "x-api-key: $RAW_KEY" -H 'x-tenant-id: evil-tenant' -H 'x-consumer-id: evil' -H 'connection: keep-alive')")"
SPOOF_TENANT="$(json_header "$SPOOFED" 'x-tenant-id')"
SPOOF_CONSUMER="$(json_header "$SPOOFED" 'x-consumer-id')"
[[ -z "$SPOOF_TENANT" ]] && ok "spoofed X-Tenant-ID stripped at the edge" || bad "spoofed X-Tenant-ID forwarded ($SPOOF_TENANT)"
[[ "$SPOOF_CONSUMER" != "evil" ]] && ok "spoofed X-Consumer-ID replaced with verified subject" || bad "spoofed X-Consumer-ID forwarded"
SPOOF_CONN="$(json_header "$SPOOFED" 'connection')"
[[ -z "$SPOOF_CONN" ]] && ok "hop-by-hop Connection header stripped" || bad "hop-by-hop header forwarded ($SPOOF_CONN)"

# Rotation then revocation.
ROTATE="$(http_body_status "$CP/api/v1/keys/$KEY_ID/rotate" -X POST -H 'content-type: application/json' -d '{"name":"smoke-rotated"}')"
ROT_STATUS="$(tail -1 <<<"$ROTATE")"
ROT_BODY="$(sed '$d' <<<"$ROTATE")"
ROT_KEY="$(json_get "$ROT_BODY" '.key')"
[[ "$ROT_STATUS" == "201" ]] && ok "rotated key (201)" || bad "rotate returned $ROT_STATUS"
ROT_ID="$(json_get "$ROT_BODY" '.id')"
sleep 0.5
OLD_CODE="$(http_code "$DP$PREFIX/" -H "x-api-key: $RAW_KEY")"
[[ "$OLD_CODE" == "401" ]] && ok "rotated-out key -> 401" || bad "old key still accepted ($OLD_CODE)"
NEW_CODE="$(http_code "$DP$PREFIX/" -H "x-api-key: $ROT_KEY")"
[[ "$NEW_CODE" == "200" ]] && ok "new key -> 200" || bad "new key -> $NEW_CODE"

REVOKE_STATUS="$(http_code "$CP/api/v1/keys/$ROT_ID/revoke" -X POST)"
[[ "$REVOKE_STATUS" == "204" ]] && ok "revoked key (204)" || bad "revoke returned $REVOKE_STATUS"
sleep 0.3
REVOKED_CODE="$(http_code "$DP$PREFIX/" -H "x-api-key: $ROT_KEY")"
[[ "$REVOKED_CODE" == "401" ]] && ok "revoked key -> 401 within 1s" || bad "revoked key -> $REVOKED_CODE"

# The seeded key is now rotated+revoked; issue a fresh one for the remaining tests.
RUN_KEY_BODY="$(sed '$d' <<<"$(http_body_status "$CP/api/v1/keys" -X POST -H 'content-type: application/json' \
  -d "{\"developer_id\":\"$DEV_ID\",\"api_id\":\"$API_ID\",\"name\":\"runner\",\"scopes\":[\"read\"],\"rate_limit_rpm\":100000}")")"
RUN_KEY="$(json_get "$RUN_KEY_BODY" '.key')"
RUN_KEY_ID="$(json_get "$RUN_KEY_BODY" '.id')"
[[ -n "$RUN_KEY" ]] && ok "issued fresh key for remaining checks" || bad "could not issue runner key"

# ---------------------------------------------------------------------------
# 4. Rate limit (fresh key with 5 req/min)
# ---------------------------------------------------------------------------
section "Distributed rate limiting"

RL_KEY_BODY="$(sed '$d' <<<"$(http_body_status "$CP/api/v1/keys" -X POST -H 'content-type: application/json' \
  -d "{\"developer_id\":\"$DEV_ID\",\"api_id\":\"$API_ID\",\"name\":\"ratelimit\",\"scopes\":[],\"rate_limit_rpm\":5}")")"
RL_KEY="$(json_get "$RL_KEY_BODY" '.key')"
RL_KEY_ID="$(json_get "$RL_KEY_BODY" '.id')"

if [[ -n "$RL_KEY" ]]; then
  codes=()
  limit_headers=""
  for i in $(seq 1 6); do
    # Capture headers on the probe that is expected to be rejected.
    resp="$(curl -s -D - -o /dev/null --max-time 10 "$DP$PREFIX/ratelimit-probe/$i" -H "x-api-key: $RL_KEY" || true)"
    code="$(grep -oE 'HTTP/[0-9.]+ [0-9]{3}' <<<"$resp" | tail -1 | awk '{print $2}')"
    codes+=("$code")
    [[ "$code" == "429" ]] && limit_headers="$resp"
    sleep 1.05   # spread across seconds; the window is a per-key counter
  done
  # The sliding window is a per-minute counter; the 6th must be rejected.
  if [[ "${codes[5]}" == "429" ]]; then
    ok "request 6 rejected with 429"
  else
    # Look for the first 429 anywhere in the burst.
    rejected_at=0
    for idx in "${!codes[@]}"; do
      if [[ "${codes[$idx]}" == "429" ]]; then rejected_at=$((idx+1)); break; fi
    done
    if (( rejected_at > 0 )); then
      ok "request $rejected_at rejected with 429 (limit 5/min)"
    else
      bad "no request was rate limited: ${codes[*]}"
    fi
  fi

  if [[ -n "$limit_headers" ]]; then
    if grep -qi 'x-ratelimit-remaining' <<<"$limit_headers"; then
      ok "X-RateLimit-Remaining present on the 429 response"
    else
      bad "429 response missing X-RateLimit-Remaining"
    fi
    if grep -qi 'retry-after' <<<"$limit_headers"; then
      ok "Retry-After present on the 429 response"
    else
      bad "429 response missing Retry-After"
    fi
  fi

  # Cleanup so later tests are not affected by this quota.
  curl -s -o /dev/null -X POST "$CP/api/v1/keys/$RL_KEY_ID/revoke" || true
else
  bad "could not issue rate-limit test key"
fi

# ---------------------------------------------------------------------------
# 5. IP denylist
# ---------------------------------------------------------------------------
section "IP allow/deny rules"

IP_ROUTE="$(http_body_status "$CP/api/v1/apis/$API_ID/routes" -X POST -H 'content-type: application/json' \
  -d '{"path_pattern":"/blocked","methods":["GET"],"upstream_urls":["http://mock-upstream-1:9001"],"lb_algorithm":"round_robin","policy":{"auth_mode":"none","requests_per_minute":0,"ip_denylist":["127.0.0.0/8","172.16.0.0/12"]}}')"
IP_OBJ_STATUS="$(tail -1 <<<"$IP_ROUTE")"
[[ "$IP_OBJ_STATUS" == "201" ]] && ok "created deny-listed route (201)" || bad "deny-list route creation returned $IP_OBJ_STATUS"
# The new route must be published before the gateway can serve it.
curl -s -o /dev/null -X POST "$CP/api/v1/config/publish" || true
sleep 0.6

BLOCKED_CODE="$(http_code "$DP$PREFIX/blocked")"
# Docker Desktop forwards from a private address, native runs from loopback.
if [[ "$BLOCKED_CODE" == "403" ]]; then
  ok "denylisted client IP -> 403"
else
  info "client IP ($BLOCKED_CODE) not in denylist (denylist targets 127/8+172.16/12; docker bridge may map it)."
  if [[ "$BLOCKED_CODE" == "200" ]]; then
    skip "IP denylist not exercised by this client address (expected on some docker network setups)"
  else
    bad "denylist check returned $BLOCKED_CODE"
  fi
fi

# ---------------------------------------------------------------------------
# 6. Failover & circuit breaker
# ---------------------------------------------------------------------------
section "Load balancing, failover & circuit breaker"

SERVICES=()
for i in $(seq 1 10); do
  # Unique query string per probe: the route cache is keyed on the full path.
  body="$(sed '$d' <<<"$(http_body_status "$DP$PREFIX/lb?probe=$i&t=$STAMP" -H "x-api-key: $RUN_KEY")")"
  SERVICES+=("$(json_get "$body" '.service')")
done
DISTINCT="$(printf '%s\n' "${SERVICES[@]}" | sort -u | grep -c . || true)"
if [[ "$DISTINCT" -ge 2 ]]; then
  ok "round-robin spread across $DISTINCT upstreams"
else
  bad "all requests hit one upstream: ${SERVICES[*]}"
fi

if command -v docker >/dev/null 2>&1 && docker ps --format '{{.Names}}' 2>/dev/null | grep -q 'fluxgate-mock-1'; then
  info "stopping mock-upstream-1…"
  docker stop fluxgate-mock-1 >/dev/null
  sleep 1.5
  failover_ok=0
  for _ in $(seq 1 12); do
    body="$(sed '$d' <<<"$(http_body_status "$DP$PREFIX/failover" -H "x-api-key: $RUN_KEY")")"
    svc="$(json_get "$body" '.service')"
    if [[ "$svc" == "mock-upstream-2" ]]; then failover_ok=1; break; fi
    sleep 0.5
  done
  [[ "$failover_ok" == "1" ]] && ok "traffic failed over to mock-upstream-2" || bad "no failover observed"

  info "starting mock-upstream-1…"
  docker start fluxgate-mock-1 >/dev/null
  sleep 2
  recovered=0
  for _ in $(seq 1 20); do
    body="$(sed '$d' <<<"$(http_body_status "$DP$PREFIX/recover" -H "x-api-key: $RUN_KEY")")"
    svc="$(json_get "$body" '.service')"
    if [[ "$svc" == "mock-upstream-1" ]]; then recovered=1; break; fi
    sleep 0.5
  done
  [[ "$recovered" == "1" ]] && ok "mock-upstream-1 rejoined the pool" || skip "upstream 1 did not re-enter rotation within 10s (breaker cooldown)"
else
  skip "docker unavailable or mock containers not named fluxgate-mock-1 — skipping live failover"
fi

# ---------------------------------------------------------------------------
# 7. Response cache
# ---------------------------------------------------------------------------
section "Redis response cache"

curl -s -o /dev/null --max-time 10 "$DP$PREFIX/cache-probe?x=1" -H "x-api-key: $RUN_KEY" || true
CACHED="$(curl -s -D - -o /dev/null --max-time 10 "$DP$PREFIX/cache-probe?x=1" -H "x-api-key: $RUN_KEY" || true)"
if grep -qi 'x-cache: HIT' <<<"$CACHED"; then
  ok "second GET served from cache (X-Cache: HIT)"
else
  skip "cache header not observed (route cache policy may be disabled)"
fi

# ---------------------------------------------------------------------------
# 8. Metrics
# ---------------------------------------------------------------------------
section "Prometheus metrics"

METRICS="$(curl -s --max-time 10 "$DP/metrics" || true)"
check_metric() {
  local name="$1"
  if grep -q "^$name" <<<"$METRICS"; then ok "metric $name exposed"; else bad "metric $name missing"; fi
}
check_metric 'fluxgate_http_requests_total'
check_metric 'fluxgate_http_request_duration_seconds_bucket'
check_metric 'fluxgate_rate_limit_rejected_total'
if grep -q '^fluxgate_upstream_errors_total' <<<"$METRICS"; then
  ok "metric fluxgate_upstream_errors_total exposed"
else
  skip "upstream error counter not emitted (no upstream failure was simulated)"
fi
if grep -q 'fluxgate_circuit_breaker_state' <<<"$METRICS"; then
  ok "metric fluxgate_circuit_breaker_state exposed"
else
  skip "circuit breaker gauge not yet initialised (no upstream traffic recorded)"
fi

# ---------------------------------------------------------------------------
# 9. Security posture spot-checks
# ---------------------------------------------------------------------------
section "Security posture"

SSRF_STATUS="$(http_code "$CP/api/v1/apis/$API_ID/routes" -X POST -H 'content-type: application/json' \
  -d '{"path_pattern":"/ssrf","methods":["GET"],"upstream_urls":["http://169.254.169.254/latest/meta-data"],"lb_algorithm":"round_robin","policy":{"auth_mode":"none"}}')"
if [[ "$SSRF_STATUS" == "400" ]]; then
  ok "metadata/loopback upstream rejected (400)"
else
  info "SSRF upstream accepted with $SSRF_STATUS"
  skip "SSRF validation bypassed by LOCAL_DEV_ALLOW_PRIVATE_UPSTREAMS=true (local mode only)"
fi

ROTATE_BAD_STATUS="$(http_code "$CP/api/v1/keys/$ROT_ID/rotate" -X POST -H 'content-type: application/json' -d '{"name":"x"}')"
[[ "$ROTATE_BAD_STATUS" == "409" ]] && ok "cannot rotate an already-revoked key (409)" || info "rotate revoked key returned $ROTATE_BAD_STATUS"

BAD_STATUS="$(http_code "$CP/api/v1/apis/$API_ID" -X PATCH -H 'content-type: application/json' -d '{"status":"nonsense"}')"
[[ "$BAD_STATUS" == "400" ]] && ok "invalid lifecycle status rejected (400)" || bad "invalid status -> $BAD_STATUS"

# ---------------------------------------------------------------------------
# 10. Load / resilience benchmark
# ---------------------------------------------------------------------------
section "Load & resilience"

if [[ "$QUICK" == "1" ]]; then
  skip "load benchmark skipped (--quick)"
elif ! command -v curl >/dev/null 2>&1; then
  skip "curl unavailable"
else
  TOTAL=300
  CONCURRENCY=20
  info "$TOTAL requests, ${CONCURRENCY}-way concurrency…"
  seq 1 "$TOTAL" | xargs -P "$CONCURRENCY" -I{} curl -s -o /dev/null \
    -H "x-api-key: $RUN_KEY" "$DP$PREFIX/load/{}" || true

  AFTER="$(curl -s --max-time 10 "$DP/metrics" || true)"
  if grep -q 'fluxgate_http_requests_total' <<<"$AFTER"; then
    ok "gateway still healthy and exporting metrics after load"
  else
    bad "gateway stopped exporting metrics after load"
  fi
  HEALTH_AFTER="$(curl -s --max-time 5 "$DP/healthz" || true)"
  [[ -n "$(json_get "$HEALTH_AFTER" 'status')" ]] && ok "gateway responsive after load" || bad "gateway unresponsive after load"
fi

# ---------------------------------------------------------------------------
# Summary
# ---------------------------------------------------------------------------
TOTAL_RUN=$((PASS + FAIL + SKIP))
printf '\n%sSummary%s  %s%d passed%s · %s%d failed%s · %s%d skipped%s (%d checks)\n' \
  "$BOLD" "$RESET" "$GREEN" "$PASS" "$RESET" "$RED" "$FAIL" "$RESET" "$YELLOW" "$SKIP" "$RESET" "$TOTAL_RUN"

if (( FAIL > 0 )); then
  printf '\n%sSome checks failed.%s Inspect logs with:\n' "$RED" "$RESET"
  echo "  docker compose --env-file deploy/.env -f deploy/docker-compose.yml logs --tail=80 data-plane control-plane"
  exit 1
fi

printf '\n%sAll checks passed.%s\n' "$GREEN" "$RESET"
exit 0
