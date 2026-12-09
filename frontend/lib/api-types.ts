/**
 * Browser-safe mirrors of the control-plane DTOs (`control-plane/src/models.rs`).
 * Keep these in sync; the UI never invents fields the API doesn't return.
 */

export type PlanTier = "starter" | "growth" | "enterprise";
export type ApiStatus = "draft" | "published" | "deprecated";
export type LbAlgorithm = "round_robin" | "least_conn";
export type AuthMode = "none" | "api_key" | "jwt" | "api_key_or_jwt";

export interface Tenant {
    id: string;
    name: string;
    plan_tier: PlanTier;
    created_at: string;
}

export interface Overview {
    tenant_id: string;
    tenant_name: string;
    plan_tier: PlanTier;
    api_count: number;
    published_api_count: number;
    route_count: number;
    developer_count: number;
    active_key_count: number;
    latest_config_version: number;
    config_published_at: string | null;
    stale_drafts: boolean;
    data_plane_url: string;
}

export interface ApiDefinition {
    id: string;
    tenant_id: string;
    name: string;
    slug: string;
    base_path: string;
    version: string;
    status: ApiStatus;
    description: string;
    openapi_spec: unknown | null;
    created_at: string;
    route_count: number | null;
}

export interface RoutePolicy {
    auth_mode: AuthMode;
    requests_per_minute: number;
    burst: number;
    fail_closed: boolean;
    ip_allowlist: string[];
    ip_denylist: string[];
    strip_prefix: boolean;
    rewrite_prefix: string | null;
    cache_enabled: boolean;
    cache_ttl_seconds: number;
    circuit_breaker_enabled: boolean;
    cb_failure_threshold: number;
    cb_cooldown_seconds: number;
    request_set_headers: Record<string, string>;
    request_remove_headers: string[];
    response_set_headers: Record<string, string>;
    jwt?: JwtPolicy | null;
}

export interface JwtPolicy {
    alg: "HS256" | "RS256";
    secret?: string | null;
    public_key_pem?: string | null;
    issuer?: string | null;
    audience?: string | null;
    leeway_seconds: number;
}

export interface RouteDefinition {
    id: string;
    tenant_id: string;
    api_id: string;
    path_pattern: string;
    methods: string[];
    upstream_urls: string[];
    lb_algorithm: LbAlgorithm;
    policy_config: RoutePolicy;
    created_at: string;
}

export interface Developer {
    id: string;
    tenant_id: string;
    email: string;
    name: string;
    created_at: string;
}

export interface ApiKeyRecord {
    id: string;
    tenant_id: string;
    developer_id: string;
    api_id: string;
    name: string;
    key_prefix: string;
    scopes: string[];
    rate_limit_rpm: number;
    request_count: number;
    last_used_at: string | null;
    revoked_at: string | null;
    expires_at: string | null;
    created_at: string;
    developer_name: string | null;
    api_name: string | null;
}

export interface CreatedKey {
    id: string;
    key: string;
    key_prefix: string;
    warning: string;
    record: ApiKeyRecord;
}

export interface Subscription {
    id: string;
    tenant_id: string;
    developer_id: string;
    api_id: string;
    plan: string;
    monthly_quota: number;
    created_at: string;
    api_name: string | null;
    api_version: string | null;
}

export interface PublishResult {
    config_version: number;
    published_at: string;
    routes: number;
    api_keys: number;
}

export interface ConfigStatus {
    latest_version: number;
    published_at: string | null;
    published_by: string | null;
    stale_drafts: boolean;
    route_count: number;
}

export interface ApiEnvelope<T> {
    data?: T;
    error?: {code: string; message: string};
}

export const DEFAULT_POLICY: RoutePolicy = {
    auth_mode: "api_key",
    requests_per_minute: 60,
    burst: 0,
    fail_closed: true,
    ip_allowlist: [],
    ip_denylist: [],
    strip_prefix: false,
    rewrite_prefix: null,
    cache_enabled: false,
    cache_ttl_seconds: 30,
    circuit_breaker_enabled: false,
    cb_failure_threshold: 5,
    cb_cooldown_seconds: 15,
    request_set_headers: {},
    request_remove_headers: [],
    response_set_headers: {},
    jwt: null,
};

export function policyFromRoute(route: RouteDefinition): RoutePolicy {
    return {...DEFAULT_POLICY, ...route.policy_config};
}
