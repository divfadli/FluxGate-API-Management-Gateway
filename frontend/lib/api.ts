/**
 * Typed fetch wrapper for the FluxGate control plane.
 *
 * Base URLs come from `NEXT_PUBLIC_*` env vars that are baked in at build time,
 * with local defaults so `npm run dev` works with zero configuration.
 */

import type {
    ApiDefinition,
    ApiKeyRecord,
    ConfigStatus,
    CreatedKey,
    Developer,
    Overview,
    PublishResult,
    RouteDefinition,
    RoutePolicy,
    Subscription,
    Tenant,
} from "./api-types";

export const CONTROL_PLANE_URL = process.env.NEXT_PUBLIC_CONTROL_PLANE_URL ?? "http://localhost:8081";
export const DATA_PLANE_URL = process.env.NEXT_PUBLIC_DATA_PLANE_URL ?? "http://localhost:8080";

export class ApiError extends Error {
    constructor(message: string, readonly status: number, readonly code?: string) {
        super(message);
        this.name = "ApiError";
    }
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
    const res = await fetch(`${CONTROL_PLANE_URL}${path}`, {
        ...init,
        headers: {
            "content-type": "application/json",
            ...(init?.headers ?? {}),
        },
        cache: "no-store",
    });

    if (res.status === 204) {
        return undefined as T;
    }

    const text = await res.text();
    const body = text ? safeJson(text) : null;

    if (!res.ok) {
        const message = (body?.error?.message as string | undefined) ?? `${res.status} ${res.statusText}`;
        throw new ApiError(message, res.status, body?.error?.code);
    }
    return body as T;
}

function safeJson(text: string): any {
    try {
        return JSON.parse(text);
    } catch {
        return null;
    }
}

// ---------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------
export const api = {
    tenant: () => request<Tenant>("/api/v1/tenant"),
    overview: () => request<Overview>("/api/v1/overview"),
    configStatus: () => request<ConfigStatus>("/api/v1/config/status"),

    apis: () => request<ApiDefinition[]>("/api/v1/apis"),
    api: (id: string) => request<{api: ApiDefinition; routes: RouteDefinition[]}>(`/api/v1/apis/${id}`),
    routes: () => request<RouteDefinition[]>("/api/v1/routes"),
    developers: () => request<Developer[]>("/api/v1/developers"),
    keys: () => request<ApiKeyRecord[]>("/api/v1/keys"),
    subscriptions: () => request<Subscription[]>("/api/v1/subscriptions"),

    // -------------------------------------------------------------------------
    // Writes
    // -------------------------------------------------------------------------
    createApi: (payload: {name: string; slug: string; base_path: string; version: string; description?: string}) =>
        request<ApiDefinition>("/api/v1/apis", {
            method: "POST",
            body: JSON.stringify(payload),
        }),

    updateApi: (
        id: string,
        payload: Partial<{
            name: string;
            description: string;
            status: string;
            openapi_spec: unknown;
        }>
    ) =>
        request<ApiDefinition>(`/api/v1/apis/${id}`, {
            method: "PATCH",
            body: JSON.stringify(payload),
        }),

    deleteApi: (id: string) => request<void>(`/api/v1/apis/${id}`, {method: "DELETE"}),

    createRoute: (
        apiId: string,
        payload: {
            path_pattern: string;
            methods: string[];
            upstream_urls: string[];
            lb_algorithm: string;
            policy: RoutePolicy;
            host?: string | null;
        }
    ) =>
        request<RouteDefinition>(`/api/v1/apis/${apiId}/routes`, {
            method: "POST",
            body: JSON.stringify(payload),
        }),

    updateRoute: (
        id: string,
        payload: Partial<{
            path_pattern: string;
            methods: string[];
            upstream_urls: string[];
            lb_algorithm: string;
            policy: RoutePolicy;
        }>
    ) =>
        request<RouteDefinition>(`/api/v1/routes/${id}`, {
            method: "PATCH",
            body: JSON.stringify(payload),
        }),

    deleteRoute: (id: string) => request<void>(`/api/v1/routes/${id}`, {method: "DELETE"}),

    createDeveloper: (payload: {email: string; name: string}) =>
        request<Developer>("/api/v1/developers", {
            method: "POST",
            body: JSON.stringify(payload),
        }),

    createKey: (payload: {
        developer_id: string;
        api_id: string;
        name: string;
        scopes: string[];
        rate_limit_rpm: number;
        expires_in_days?: number | null;
    }) =>
        request<CreatedKey>("/api/v1/keys", {
            method: "POST",
            body: JSON.stringify(payload),
        }),

    rotateKey: (id: string, name: string) =>
        request<CreatedKey>(`/api/v1/keys/${id}/rotate`, {
            method: "POST",
            body: JSON.stringify({name}),
        }),

    revokeKey: (id: string) => request<void>(`/api/v1/keys/${id}/revoke`, {method: "POST"}),

    createSubscription: (payload: {developer_id: string; api_id: string; plan: string}) =>
        request<Subscription>("/api/v1/subscriptions", {
            method: "POST",
            body: JSON.stringify(payload),
        }),

    publishConfig: () => request<PublishResult>("/api/v1/config/publish", {method: "POST"}),
};

// ---------------------------------------------------------------------------
// Data plane helpers
// ---------------------------------------------------------------------------
export interface PlaygroundResult {
    ok: boolean;
    status: number;
    durationMs: number;
    headers: Record<string, string>;
    body: string;
}

/** Fire a request straight at the local data plane from the browser. */
export async function runPlaygroundRequest(input: {
    path: string;
    method: string;
    apiKey?: string;
    bearer?: string;
    body?: string;
}): Promise<PlaygroundResult> {
    const started = performance.now();
    const headers: Record<string, string> = {accept: "application/json"};
    if (input.apiKey) headers["x-api-key"] = input.apiKey;
    if (input.bearer) headers.authorization = `Bearer ${input.bearer}`;

    try {
        const res = await fetch(`${DATA_PLANE_URL}${input.path}`, {
            method: input.method,
            headers,
            body: input.method === "GET" || input.method === "HEAD" || !input.body ? undefined : input.body,
            cache: "no-store",
        });
        const text = await res.text();
        const outHeaders: Record<string, string> = {};
        res.headers.forEach((value, key) => {
            // `set-cookie` can't be read cross-origin; skip noisy/irrelevant ones.
            if (key !== "set-cookie") outHeaders[key] = value;
        });
        return {
            ok: res.ok,
            status: res.status,
            durationMs: Math.round(performance.now() - started),
            headers: outHeaders,
            body: text,
        };
    } catch (err) {
        return {
            ok: false,
            status: 0,
            durationMs: Math.round(performance.now() - started),
            headers: {},
            body:
                err instanceof Error
                    ? `Network error: ${err.message}\n\nIs the data plane running on ${DATA_PLANE_URL}?`
                    : "Network error",
        };
    }
}

/** Scrape the data plane /metrics and extract a few headline numbers. */
export async function scrapeMetrics(): Promise<Record<string, number>> {
    const res = await fetch(`${DATA_PLANE_URL}/metrics`, {cache: "no-store"});
    if (!res.ok) throw new ApiError(`metrics ${res.status}`, res.status);
    const text = await res.text();
    const out: Record<string, number> = {};
    for (const line of text.split("\n")) {
        if (!line || line.startsWith("#")) continue;
        const match = /^([a-zA-Z_][\w]*)(\{[^}]*\})?\s+([0-9.eE+-]+)$/.exec(line.trim());
        if (!match) continue;
        const [, name, , value] = match;
        const numeric = Number(value);
        if (!Number.isFinite(numeric)) continue;
        out[name] = (out[name] ?? 0) + numeric;
    }
    return out;
}
