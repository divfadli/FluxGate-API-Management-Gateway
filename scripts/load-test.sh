#!/usr/bin/env bash
# Lightweight load + resilience benchmark against the local data plane.
#
#   ./scripts/load-test.sh [requests] [concurrency] [path] [api_key]
#
# Defaults: 500 requests, 25 concurrency, path /v1/payments/charges, API key from
# the SEED_KEY env var. Run scripts/seed.sh first and export its key:
#
#   KEY=fg_live_… ./scripts/load-test.sh

set -uo pipefail

REQUESTS="${1:-500}"
CONCURRENCY="${2:-25}"
PATH_TO_HIT="${3:-/v1/payments/charges}"
API_KEY="${4:-${SEED_KEY:-}}"
DP="${DP_URL:-http://localhost:${DP_PORT:-8080}}"

BOLD=$'\033[1m'; RESET=$'\033[0m'; DIM=$'\033[2m'
GREEN=$'\033[32m'; RED=$'\033[31m'; YELLOW=$'\033[33m'

if ! curl -s -o /dev/null --max-time 3 "$DP/healthz"; then
  echo "${RED}data plane not reachable at $DP${RESET} — start the stack first." >&2
  exit 1
fi

AUTH_ARGS=()
if [[ -n "$API_KEY" ]]; then
  AUTH_ARGS=(-H "x-api-key: $API_KEY")
else
  echo "${YELLOW}no API key supplied (SEED_KEY / arg 4) — path must be public.${RESET}"
fi

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

echo "${BOLD}FluxGate load test${RESET}"
echo "  ${DIM}target${RESET}      $DP$PATH_TO_HIT"
echo "  ${DIM}requests${RESET}    $REQUESTS"
echo "  ${DIM}concurrency${RESET} $CONCURRENCY"
echo

before_total="$(curl -s --max-time 5 "$DP/metrics" | grep '^fluxgate_http_requests_total' | awk '{s+=$NF} END{print s+0}')"
start_ms="$(date +%s%3N)"

# Emit one line per request: "<status> <seconds>"
seq 1 "$REQUESTS" | xargs -P "$CONCURRENCY" -I{} sh -c '
  url="$1"; shift
  code=$(curl -s -o /dev/null -w "%{http_code} %{time_total}" --max-time 20 "$@" "$url")
  echo "$code"
' _ "$DP$PATH_TO_HIT" "${AUTH_ARGS[@]}" > "$scratch/results.txt" 2>/dev/null

end_ms="$(date +%s%3N)"
wall_s="$(awk -v a="$start_ms" -v b="$end_ms" 'BEGIN{printf "%.2f", (b-a)/1000}')"

awk -v wall="$wall_s" -v total="$REQUESTS" '
{
  n++; status[$1]++; t[n]=$2; sum+=$2
  if ($1 >= 500) errors++
}
END {
  m=asort(t)
  p = function(q) { idx = int(q*m); if (idx < 1) idx = 1; if (idx > m) idx = m; return t[idx] }
  printf "  \033[2mstatus codes\033[0m\n"
  for (s in status) printf "    %-4s %d\n", s, status[s]
  printf "  \033[2mlatency (s)\033[0m\n"
  printf "    p50 %.4f   p95 %.4f   p99 %.4f   max %.4f\n", p(0.50), p(0.95), p(0.99), t[m]
  printf "  \033[2mthroughput\033[0m\n"
  printf "    %.1f req/s wall-clock\n", total/wall
  printf "  \033[2merrors\033[0m\n"
  printf "    5xx: %d (%.2f%%)\n", errors+0, (errors+0)*100/total
}' "$scratch/results.txt" 2>/dev/null || {
  # Fallback when the local awk lacks asort() (e.g. mawk).
  echo "  ${DIM}latency${RESET}    (aggregate, awk without asort)"
  awk '{n++; sum+=$2; if ($1>=500) e++} END {printf "    mean %.4f s over %d requests, 5xx=%d\n", sum/n, n, e+0}' "$scratch/results.txt"
}

after_total="$(curl -s --max-time 5 "$DP/metrics" | grep '^fluxgate_http_requests_total' | awk '{s+=$NF} END{print s+0}')"
delta=$((after_total - before_total))

echo
echo "  ${DIM}server counter delta${RESET} $delta (expected ≈ $REQUESTS plus health probes)"
tail -1 <<<"$(curl -s --max-time 5 "$DP/healthz")" | grep -q 'ok' \
  && echo "  ${GREEN}gateway healthy after load${RESET}" \
  || echo "  ${RED}gateway unhealthy after load${RESET}"

# --- resilience: is the circuit breaker observable? --------------------------
cb_open="$(curl -s --max-time 5 "$DP/metrics" | awk '/^fluxgate_circuit_breaker_state/ { if ($NF >= 2) c++ } END { print c+0 }')"
if (( cb_open > 0 )); then
  echo "  ${YELLOW}$cb_open upstream(s) with an OPEN circuit breaker${RESET}"
fi
