# FluxGate — API Management & Gateway (Local MVP)

A local-first API gateway SaaS: a Rust data plane (Tokio/Hyper/Tower) fronting a
Rust control plane (Axum/PostgreSQL), a NATS config bus, Redis for rate limiting
and response caching, and a Next.js operations & developer console.

Everything below runs on one laptop with `docker compose`.

---

## 1. Folder tree

The repo is split into a **`backend/`** (Rust workspace) and a **`frontend/`**
(Next.js console), with deployment and tooling shared at the root.

```
fluxgate/
├── backend/                        # ── BACKEND (Rust workspace) ──
│   ├── Cargo.toml                  # cargo workspace manifest
│   ├── Cargo.lock
│   ├── Dockerfile.data-plane       # build from the workspace root
│   ├── Dockerfile.control-plane
│   ├── Dockerfile.mock-upstream
│   ├── shared-types/               # shared DTOs: GatewaySnapshot, RouteConfig, NATS subjects, key hashing
│   │   └── src/{lib,config,bus,keys}.rs
│   ├── data-plane/                 # :8080  Rust gateway (Tokio · Hyper · Tower)
│   │   ├── src/
│   │   │   ├── main.rs             #   listener, /metrics, /healthz, CORS, graceful conn handling
│   │   │   ├── proxy.rs            #   the ordered request pipeline (the hot path)
│   │   │   ├── state.rs            #   ArcSwap<CompiledConfig>, route matching, overlays
│   │   │   ├── upstream.rs         #   LB (round-robin/least-conn), circuit breaker, SSRF guard
│   │   │   ├── security.rs         #   header sanitization, IP rules, API-key/JWT auth
│   │   │   ├── redis_store.rs      #   Lua rate limiter + response cache
│   │   │   ├── config_sync.rs      #   bootstrap fetch + NATS subscribe + atomic swap
│   │   │   └── metrics.rs          #   Prometheus registry
│   │   └── tests/config_swap.rs    #   atomic-swap + route-match integration tests
│   ├── control-plane/              # :8081  Axum management API
│   │   ├── migrations/0001_init.sql
│   │   └── src/
│   │       ├── main.rs             #   router, CORS, DB/NATS connect-with-retry
│   │       ├── handlers.rs         #   REST endpoints
│   │       ├── models.rs           #   request/response DTOs
│   │       ├── config_compiler.rs  #   DB -> GatewaySnapshot -> config_versions -> NATS
│   │       ├── api_keys.rs         #   CSPRNG key generation + HMAC hashing
│   │       └── ssrf.rs             #   upstream URL validation (anti-SSRF)
│   └── mock-upstream/              # :9001-9002  echo/echo/health test upstreams
│
├── frontend/                       # ── FRONTEND (Next.js) ──
│   ├── Dockerfile                  # multi-stage standalone build
│   ├── package.json
│   ├── app/{page,apis,developers,playground}/page.tsx
│   ├── app/globals.css
│   ├── components/{ui,modal,key-reveal,sparkline,icons,nav-links}.tsx
│   └── lib/{api,api-types}.ts
│
├── deploy/                         # orchestration shared by both sides
│   ├── docker-compose.yml
│   ├── prometheus.yml
│   └── .env.example                # committed local defaults (never reuse in prod)
└── scripts/
    ├── test-local.sh               # smoke + security + failover + metrics suite
    ├── seed.sh                     # deterministic demo data
    └── load-test.sh                # load & resilience benchmark
```

**Why this split:** `backend/` is a single Cargo workspace, so the three Rust
binaries share one dependency-resolution and one Docker build cache; the frontend
is independently installable/deployable and its Docker context stays small (no
`target/` noise). `deploy/` and `scripts/` remain root-level because they
orchestrate both halves.

Ports: **3000** console · **8080** gateway · **8081** control plane · **9001–9002** mock upstreams
· **5432** PostgreSQL · **6379** Redis · **4222** NATS · **9090** Prometheus.

---

## 2. Local setup & test runbook

### 2.1 Prerequisites

- Docker Desktop (or Docker Engine + Compose v2)
- ~6 GB free disk for Rust build layers, `curl` for the test script
- Optional: `jq` (the test script falls back to `sed` without it)

### 2.2 Start the stack

```bash
cd fluxgate

cp deploy/.env.example deploy/.env          # local secrets, documented as dev-only

docker compose --env-file deploy/.env -f deploy/docker-compose.yml up -d --build
docker compose --env-file deploy/.env -f deploy/docker-compose.yml ps   # wait for "healthy"
```

> **Port conflicts.** Every host port is a variable in `deploy/.env`
> (`WEB_PORT`, `DP_PORT`, `CP_PORT`, `MOCK1_PORT`, `MOCK2_PORT`,
> `POSTGRES_PORT`, `REDIS_PORT`, `NATS_PORT`, `NATS_MONITOR_PORT`,
> `PROMETHEUS_PORT`). If another local project already owns 5432/6379/4222,
> override them — e.g. `REDIS_PORT=16379 POSTGRES_PORT=15432 NATS_PORT=14222`.
> The scripts honour the same variables (`CP_PORT=… ./scripts/test-local.sh`).
> All `--env-file deploy/.env` flags below assume this layout.

First build takes a few minutes (compiling the Rust workspace). Subsequent
starts are seconds.

| Service | URL | Health |
|---|---|---|
| Console | http://localhost:3000 | `/` |
| Gateway | http://localhost:8080 | `/healthz`, `/metrics` |
| Control plane | http://localhost:8081 | `/healthz` |
| Prometheus | http://localhost:9090 | `/targets` |
| Mock upstream 1 / 2 | http://localhost:9001, :9002 | `/health` |

The console runs in the browser, so it calls the control plane and the gateway
cross-origin. The data plane therefore answers CORS for exactly one origin
(`CORS_ALLOW_ORIGIN`, default `http://localhost:3000`) and exposes
`X-Request-Id`, `X-Cache`, `X-RateLimit-Remaining`, `Retry-After` and
`X-Fluxgate-*` to it — credentials still travel as explicit headers, never cookies.

### 2.3 Seed demo data

```bash
./scripts/seed.sh
```

Creates a published API (`/v1/payments`), two routes, a developer, a Growth
subscription and an API key, then publishes config **v1**. Copy the printed key.

### 2.4 Verify end-to-end

```bash
./scripts/test-local.sh            # full suite (~1-2 min, includes failover)
./scripts/test-local.sh --quick    # skip the load benchmark
```

The suite drives the real stack: config publish + hot-reload timing, missing /
invalid / valid / revoked keys, header-spoof stripping, rate limiting, IP rules,
round-robin spread, container failover, cache headers, Prometheus metric
presence and a load run.

### 2.5 Manual smoke tests

```bash
KEY=fg_live_xxxxxxxx_yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy

# 401 — no credential
curl -i http://localhost:8080/v1/payments/charges

# 200 — proxied, tenant/consumer identity injected
curl -s http://localhost:8080/v1/payments/charges -H "x-api-key: $KEY" | head -c 400

# public route (auth_mode = none)
curl -s http://localhost:8080/v1/payments/public/status

# 429 — exceed the per-key limit
for i in $(seq 1 10); do curl -s -o /dev/null -w '%{http_code} ' \
  http://localhost:8080/v1/payments/charges -H "x-api-key: $KEY"; done; echo

# metrics
curl -s http://localhost:8080/metrics | grep -E '^fluxgate_(http_requests_total|http_request_duration_seconds_bucket)'
```

### 2.6 Load / resilience

```bash
KEY=fg_live_… ./scripts/load-test.sh 500 25 /v1/payments/charges "$KEY"
```

### 2.7 Stop

```bash
docker compose --env-file deploy/.env -f deploy/docker-compose.yml down       # keep volumes
docker compose --env-file deploy/.env -f deploy/docker-compose.yml down -v    # wipe postgres data
```

### 2.8 Running pieces outside Docker (optional)

```bash
# Rust side — run from the backend workspace so cargo can resolve members
cd backend
wsl bash -lc 'cd /mnt/c/.../fluxgate/backend && PORT=9001 cargo run -p fluxgate-mock-upstream'
wsl bash -lc 'cd /mnt/c/.../fluxgate/backend && DATABASE_URL=postgres://fluxgate:fluxgate@localhost:15432/fluxgate cargo run -p fluxgate-control-plane'
wsl bash -lc 'cd /mnt/c/.../fluxgate/backend && cargo run -p fluxgate-data-plane'

# Frontend
cd ../frontend && npm install && npm run dev
```

---

## 3. Architecture at a glance

```mermaid
flowchart LR
  subgraph Edge
    C[Client / Developer]
  end

  C -->|HTTP :8080| DP
  subgraph DP[Data Plane · Rust Tokio/Hyper/Tower]
    direction TB
    R[Route match] --> IP[IP allow/deny]
    IP --> AUTH[API key / JWT]
    AUTH --> RL[Redis rate limit]
    RL --> CACHE[Response cache]
    CACHE --> CB[Transform + circuit breaker]
  end

  CB --> U1[mock-upstream-1 :9001]
  CB --> U2[mock-upstream-2 :9002]
  DP <-->|Lua counters + cache| RD[(Redis)]
  DP <-->|snapshot + fast-path events| NATS[(NATS)]
  NATS <--> CP
  subgraph CP[Control Plane · Axum]
    API[REST /api/v1] --> PG[(PostgreSQL)]
    API --> PUB[Config compiler]
  end
  PUB -->|config_versions| PG
  WEB[Next.js :3000] --> API
  WEB -->|playground| DP
  PROM[Prometheus :9090] -->|scrape /metrics| DP
```

---

## 4. Implementation

### 4.1 Data Plane (`backend/data-plane/`)

The pipeline is executed in this fixed order per request (`proxy.rs`):

1. **Telemetry & request id** — UUIDv7 in `X-Request-Id`, histogram timer start.
2. **Route match** — longest path prefix + optional host + method, against an
   immutable `ArcSwap<CompiledConfig>` snapshot. Miss → `404`.
3. **IP access control** — denylist wins; non-empty allowlist is mandatory. → `403`.
4. **Auth** — `X-API-Key` (HMAC-verified against the in-memory key table) or
   `Authorization: Bearer` (HS256/RS256, `exp`/`nbf`/`iss`/`aud` validated,
   algorithm pinned). Fail closed → `401` + `WWW-Authenticate`.
5. **Distributed rate limit** — single Redis `EVAL` sliding-window counter keyed
   `fg:rl:{tenant}:{route}:{subject}`. Over quota → `429` with
   `X-RateLimit-Remaining` + `Retry-After`. Redis down → `503` (configurable
   fail-open per route).
6. **Response cache (GET)** — key
   `fg:cache:{tenant}:{route}:sha256(method|path|query|subject|vary)`.
7. **Transform → circuit breaker → proxy** — sanitize, inject verified identity,
   select upstream, forward with a pooled Hyper client.

**Zero-downtime config reload.** `AppState::apply` performs a single
`ArcSwap::store` of a freshly compiled `CompiledConfig`. In-flight requests hold
their own `Arc` and complete against the old snapshot, so a publish never drops a
connection. Payloads that fail validation are rejected and the previous snapshot
keeps serving (`fluxgate_config_reload_failures_total`).

**Load balancing.** Round-robin uses an `AtomicUsize` per route; least-conn sorts
targets by an active-connection counter. Both skip targets whose breaker refuses.

**Circuit breaker.** Three states per upstream URL (`Closed → Open → HalfOpen`),
shared across routes pointing at the same service and preserved across config
swaps. `Open` after N consecutive 5xx/timeouts, cooldown, then at most
`half_open_max_probes` concurrent probes. Exposed as
`fluxgate_circuit_breaker_state` (0/1/2).

**Config sync.** On boot and after every NATS reconnect the plane fetches
`/api/v1/bootstrap-snapshot` to reconcile missed events, then holds three
subscriptions: `fluxgate.config.updated` (full swap), `fluxgate.key.revoked` and
`fluxgate.ip.blocked` (fast-path overlays). Overlays apply on top of any snapshot,
so a stale publish can never un-revoke a key.

**Metrics** (`GET /metrics`, Prometheus text): `fluxgate_http_requests_total`
{tenant,api,route,method,status}, `fluxgate_http_request_duration_seconds`
(histogram with sub-millisecond buckets), `fluxgate_rate_limit_rejected_total`,
`fluxgate_upstream_errors_total`, `fluxgate_circuit_breaker_state`,
`fluxgate_cache_events_total`, `fluxgate_ip_rejected_total`,
`fluxgate_auth_failures_total`, `fluxgate_config_version`,
`fluxgate_config_reloads_total`.

### 4.2 Control Plane (`backend/control-plane/`)

| Method | Endpoint | Purpose |
|---|---|---|
| GET | `/api/v1/overview` | dashboard counters |
| GET/POST | `/api/v1/apis` | catalog list / register |
| GET/PATCH/DELETE | `/api/v1/apis/{id}` | detail / lifecycle status / delete |
| POST | `/api/v1/apis/{id}/routes` | add route + policy |
| GET | `/api/v1/routes` | all routes |
| PATCH/DELETE | `/api/v1/routes/{id}` | update policy / delete |
| GET/POST | `/api/v1/developers` | developer registration |
| GET/POST | `/api/v1/keys` | list / issue (secret returned once) |
| POST | `/api/v1/keys/{id}/rotate` | revoke + reissue atomically |
| POST | `/api/v1/keys/{id}/revoke` | instant revocation |
| GET/POST | `/api/v1/subscriptions` | plan & quota |
| POST | `/api/v1/config/publish` | compile → persist → broadcast |
| GET | `/api/v1/config/status` | published version + draft detection |
| GET | `/api/v1/bootstrap-snapshot` | internal: latest snapshot for the data plane |

`config_compiler.rs` joins published APIs + routes + active keys into a
`GatewaySnapshot`, inserts a `config_versions` row, then publishes on NATS. Route
policy (auth mode, rate limit, IP lists, cache, breaker, header transforms, JWT)
is stored as JSONB and compiled into typed `RouteConfig`s so the data plane never
parses YAML/JSON policy at request time.

### 4.3 Security & config sync guardrails

Implemented in this MVP:

- **API keys** — `fg_live_<8-char-prefix>_<32-char-secret>` from `OsRng`. Only
  `key_prefix` (indexed, non-secret) and `HMAC-SHA256(pepper, raw)` are stored;
  verification is constant-time (`subtle::ConstantTimeEq`). Rotation is a single
  transaction (revoke old + insert new) and then a fast-path NATS event.
- **JWT** — algorithm pinned per policy, `exp`/`nbf` enforced with optional
  leeway, `iss`/`aud` checked, `decode_header` alg mismatch rejected. `alg: none`
  and HS/RS confusion fail closed. Codes that cannot verify reject the request.
- **SSRF** — the control plane resolves every upstream host and rejects
  loopback, link-local (incl. `169.254.169.254`), RFC1918, CGNAT, and
  unspecified/broadcast targets unless `LOCAL_DEV_ALLOW_PRIVATE_UPSTREAMS=true`.
  The data plane re-checks the selected target before forwarding.
- **Header hardening** — hop-by-hop headers and spoofable identity headers
  (`X-Tenant-ID`, `X-Consumer-ID`, `X-Authenticated-Scopes`, `X-Forwarded-*`,
  `X-API-Key`) are stripped at the edge, then trusted values are injected.
  Configuration cannot override reserved header names (rejected with `400`).
- **Tenant isolation** — every control-plane query filters on `tenant_id`; Redis
  keys and cache digests embed tenant, route and authenticated subject, so two
  consumers can never share a quota bucket or read each other's cached response.
- **Safe defaults** — no real secrets in the repo; `deploy/.env.example` carries
  explicit local-only values with a warning banner.

**Simplified for the local MVP — production hardening required:**

| Area | Local MVP | Production |
|---|---|---|
| Control-plane authn | no admin auth (single local tenant) | OIDC/SSO + RBAC + audit log |
| API key hash | HMAC-SHA256 + pepper (fast, constant-time) | Argon2id per-key KDF or KMS-backed HMAC |
| Secrets management | `.env` file | Vault/KMS, rotation, no secrets on disk |
| Cache/limit store | single Redis | Redis Cluster + per-node Lua fallback bucket |
| Config bus | Core NATS, at-most-once | JetStream durable consumer + replay |
| Proxied body | buffered (needed for cache/transform) | streaming with backpressure, size limits |
| JWT keys | static secret / PEM in config | JWKS fetch + rotation + caching |
| TLS | terminated outside | mTLS between planes, HSTS, TLS 1.3 |

### 4.4 Next.js UI/UX (`frontend/`)

Four screens, all wired to the live API (no mock data):

- **Overview** (`/`) — live RPS, p95 latency and upstream error rate sparklines
  sampled from the data plane every 3s, active route table, published config
  version + draft indicator, one-click navigation.
- **API Catalog** (`/apis`) — API list with lifecycle badges, per-route policy
  studio (auth mode, rate limit, IP allow/deny, cache, breaker, path stripping),
  and a prominent **Publish config** action with clear state feedback
  (`live vN` vs `draft changes`).
- **Developers & Keys** (`/developers`) — developer registration, key table with
  prefix-only display, create/rotate/revoke, and a one-time secret modal that
  requires an explicit acknowledgement before dismissal, plus quota view.
- **Docs & Playground** (`/playground`) — endpoint catalog, auth header preview
  and a request runner that fires straight at `localhost:8080`, showing status,
  round-trip latency, upstream/cache headers and formatted body.

Design decisions: dense monospace-first layout, WCAG-AA contrast on every
foreground/background pair, visible focus rings, `aria-current` navigation,
reduced-motion support, explicit loading / error / empty states for each panel.

---

## 5. Local test suite coverage

`scripts/test-local.sh` maps 1:1 to the PRD/TRD acceptance criteria:

| # | Scenario | Assertion |
|---|---|---|
| 1 | Hot-reload | publish → data plane reports the new `config_version` in < 1000 ms |
| 2 | Auth enforcement | 401 missing, 401 invalid, 200 valid, 401 after rotate/revoke |
| 3 | Distributed rate limit | 6th request in a 5/min window → `429` + rate-limit header |
| 4 | Failover | `docker stop fluxgate-mock-1` → traffic served by mock-2; restart → rejoins |
| 5 | Load benchmark | 300 requests @ 20 concurrency, gateway healthy + metrics still exported |
| 6 | Observability | required metric families present on `/metrics` |
| 7 | Security posture | metadata-IP upstream rejected, spoofed identity stripped, revoked-key rotation rejected |

---

## 6. Troubleshooting

- **`port is already allocated`** — stop whatever holds 3000/8080/8081/5432/6379/9090.
- **Data plane healthy but every request 404s** — nothing published yet; run
  `./scripts/seed.sh` or press *Publish config* in the console.
- **429 unexpectedly** — rate-limit windows are per API key; issue a fresh key or
  use the seeded `demo` key.
- **Breaker stuck open** — cooldown is configured per route; restarting
  `mock-upstream-1` re-enters rotation after the cooldown (see `Release`/`Open` logs).
- **`cargo check` fails on `uuid`** — this repo pins `uuid 1.11` for rustc ≤ 1.88.
- **Web build `module is not defined`** — `next.config.mjs` must use ESM `export default`.
