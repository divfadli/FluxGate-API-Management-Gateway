"use client";

import {useCallback, useEffect, useState} from "react";
import {api, DATA_PLANE_URL, runPlaygroundRequest} from "@/lib/api";
import type {ApiDefinition, ApiKeyRecord, RouteDefinition} from "@/lib/api-types";
import {Field} from "@/components/modal";
import {Play} from "@/components/icons";
import {Badge, EmptyState, ErrorState, Panel, Skeleton} from "@/components/ui";

interface Outcome {
    ok: boolean;
    status: number;
    durationMs: number;
    headers: Record<string, string>;
    body: string;
}

export default function PlaygroundPage() {
    const [apis, setApis] = useState<ApiDefinition[]>([]);
    const [routes, setRoutes] = useState<RouteDefinition[]>([]);
    const [keys, setKeys] = useState<ApiKeyRecord[]>([]);
    const [selectedRoute, setSelectedRoute] = useState<string | null>(null);

    const [loading, setLoading] = useState(true);
    const [error, setError] = useState<string | null>(null);

    const [path, setPath] = useState("");
    const [method, setMethod] = useState("GET");
    const [apiKey, setApiKey] = useState("");
    const [bearer, setBearer] = useState("");
    const [body, setBody] = useState("");
    const [running, setRunning] = useState(false);
    const [outcome, setOutcome] = useState<Outcome | null>(null);

    const load = useCallback(async () => {
        try {
            const [apiList, routeList, keyList] = await Promise.all([api.apis(), api.routes(), api.keys()]);
            setApis(apiList);
            setRoutes(routeList);
            setKeys(keyList.filter((k) => !k.revoked_at));
            setLoading(false);
        } catch (err) {
            setError(err instanceof Error ? err.message : "unknown error");
            setLoading(false);
        }
    }, []);

    useEffect(() => {
        void load();
    }, [load]);

    const route = routes.find((r) => r.id === selectedRoute) ?? null;
    const activeApis = apis.filter((a) => a.status === "published");

    /** Public path a caller must actually hit: API base path + route pattern. */
    function effectivePath(pattern: string, apiId: string): string {
        const owner = apis.find((a) => a.id === apiId);
        const base = (owner?.base_path ?? "").replace(/\/$/, "");
        const trimmed = pattern.replace(/^\//, "");
        const joined = trimmed ? `${base}/${trimmed}` : base || "/";
        return joined.startsWith("/") ? joined : `/${joined}`;
    }

    function pickRoute(id: string) {
        setSelectedRoute(id);
        const r = routes.find((x) => x.id === id);
        if (r) {
            setPath(effectivePath(r.path_pattern, r.api_id));
            setMethod(r.methods[0] ?? "GET");
        }
    }

    async function fire() {
        setRunning(true);
        setOutcome(null);
        const res = await runPlaygroundRequest({
            path: path.startsWith("/") ? path : `/${path}`,
            method,
            apiKey: apiKey || undefined,
            bearer: bearer || undefined,
            body,
        });
        setOutcome(res);
        setRunning(false);
    }

    if (loading) return <Skeleton rows={5} />;

    return (
        <div className="space-y-5">
            <div>
                <h1 className="text-lg font-semibold tracking-tight">Docs &amp; playground</h1>
                <p className="mt-1 text-xs text-muted">
                    Requests are sent directly from your browser to the local data plane at{" "}
                    <span className="font-mono text-accent">{DATA_PLANE_URL}</span>.
                </p>
            </div>

            {error && <ErrorState message={error} onRetry={() => void load()} />}

            <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
                <Panel title="Endpoint catalog" dense>
                    {routes.length === 0 ? (
                        <div className="p-4">
                            <EmptyState
                                title="No endpoints published"
                                body="Create an API, add a route, and publish the configuration."
                            />
                        </div>
                    ) : (
                        <ul className="max-h-[420px] divide-y divide-border/60 overflow-y-auto">
                            {routes.map((r) => {
                                const owner = apis.find((a) => a.id === r.api_id);
                                const selected = r.id === selectedRoute;
                                return (
                                    <li key={r.id}>
                                        <button
                                            type="button"
                                            onClick={() => pickRoute(r.id)}
                                            className={`flex w-full flex-col gap-1 px-4 py-2.5 text-left transition-colors ${
                                                selected ? "bg-raised/60" : "hover:bg-raised/30"
                                            }`}
                                        >
                                            <div className="flex items-center gap-2">
                                                {r.methods.map((m) => (
                                                    <span
                                                        key={m}
                                                        className="rounded border border-accent/30 bg-accent/10 px-1.5 py-0.5 font-mono text-2xs text-accent"
                                                    >
                                                        {m}
                                                    </span>
                                                ))}
                                                <code className="font-mono text-xs text-ink">
                                                    {effectivePath(r.path_pattern, r.api_id)}
                                                </code>
                                            </div>
                                            <div className="flex items-center gap-1.5">
                                                {owner && <Badge tone="idle">{owner.version}</Badge>}
                                                <span className="text-2xs text-muted">{owner?.name ?? ""}</span>
                                            </div>
                                        </button>
                                    </li>
                                );
                            })}
                        </ul>
                    )}
                </Panel>

                <Panel title="Request">
                    <div className="space-y-3">
                        <div className="grid grid-cols-[120px_1fr] gap-3">
                            <Field label="Method" htmlFor="pg-method">
                                <select
                                    id="pg-method"
                                    className="fg-input"
                                    value={method}
                                    onChange={(e) => setMethod(e.target.value)}
                                >
                                    {["GET", "POST", "PUT", "PATCH", "DELETE"].map((m) => (
                                        <option key={m} value={m}>
                                            {m}
                                        </option>
                                    ))}
                                </select>
                            </Field>
                            <Field label="Path" htmlFor="pg-path">
                                <input
                                    id="pg-path"
                                    className="fg-input"
                                    value={path}
                                    onChange={(e) => setPath(e.target.value)}
                                    placeholder="/v1/payments/charges"
                                />
                            </Field>
                        </div>

                        <div className="grid grid-cols-2 gap-3">
                            <Field label="X-API-Key" htmlFor="pg-key">
                                <input
                                    id="pg-key"
                                    className="fg-input"
                                    value={apiKey}
                                    onChange={(e) => setApiKey(e.target.value)}
                                    placeholder="fg_live_…"
                                    autoComplete="off"
                                    spellCheck={false}
                                />
                            </Field>
                            <Field label="Bearer token" htmlFor="pg-jwt" hint="alternative to API key">
                                <input
                                    id="pg-jwt"
                                    className="fg-input"
                                    value={bearer}
                                    onChange={(e) => setBearer(e.target.value)}
                                    placeholder="eyJhbGciOi…"
                                    autoComplete="off"
                                    spellCheck={false}
                                />
                            </Field>
                        </div>

                        {method !== "GET" && method !== "HEAD" && (
                            <Field label="Body (JSON)" htmlFor="pg-body">
                                <textarea
                                    id="pg-body"
                                    className="fg-input min-h-[90px]"
                                    value={body}
                                    onChange={(e) => setBody(e.target.value)}
                                    placeholder='{ "amount": 100 }'
                                    spellCheck={false}
                                />
                            </Field>
                        )}

                        {keys.length > 0 && (
                            <p className="text-2xs text-muted">
                                {keys.length} active key prefix(es) available — full secrets are never retrievable,
                                paste one you stored earlier.
                            </p>
                        )}

                        <button
                            type="button"
                            onClick={() => void fire()}
                            disabled={running || !path.trim()}
                            className="fg-button-primary gap-2"
                        >
                            <Play className="h-3.5 w-3.5" />
                            {running ? "Sending…" : "Send request"}
                        </button>
                    </div>
                </Panel>
            </div>

            {route && (
                <Panel title="Endpoint definition">
                    <div className="grid grid-cols-1 gap-3 text-xs sm:grid-cols-3">
                        <div>
                            <p className="fg-label">Auth</p>
                            <p className="mt-0.5 font-mono text-ink">{route.policy_config.auth_mode}</p>
                        </div>
                        <div>
                            <p className="fg-label">Rate limit</p>
                            <p className="mt-0.5 font-mono text-ink">
                                {route.policy_config.requests_per_minute > 0
                                    ? `${route.policy_config.requests_per_minute}/min`
                                    : "unlimited"}
                            </p>
                        </div>
                        <div>
                            <p className="fg-label">Upstreams</p>
                            <p className="mt-0.5 truncate font-mono text-ink">{route.upstream_urls.join(", ")}</p>
                        </div>
                    </div>
                    {activeApis.length === 0 && (
                        <p className="mt-3 text-2xs text-warn">
                            This route belongs to an API that isn&apos;t published — the gateway will 404 until you
                            publish it.
                        </p>
                    )}
                </Panel>
            )}

            <Panel title="Response" dense>
                {!outcome ? (
                    <div className="p-4">
                        <EmptyState
                            title="No response yet"
                            body="Pick an endpoint (or type a path) and send a request to see status, latency and headers."
                        />
                    </div>
                ) : (
                    <div className="space-y-3 p-4">
                        <div className="flex flex-wrap items-center gap-2">
                            <Badge tone={outcome.ok ? "ok" : outcome.status === 0 ? "danger" : "warn"}>
                                {outcome.status === 0 ? "network error" : `HTTP ${outcome.status}`}
                            </Badge>
                            <span className="font-mono text-2xs text-muted">{outcome.durationMs} ms round-trip</span>
                            {outcome.headers["x-cache"] && (
                                <Badge tone="accent">cache {outcome.headers["x-cache"]}</Badge>
                            )}
                            {outcome.headers["x-fluxgate-upstream"] && (
                                <Badge tone="idle">upstream {outcome.headers["x-fluxgate-upstream"]}</Badge>
                            )}
                            {outcome.headers["x-request-id"] && (
                                <span className="font-mono text-2xs text-muted">
                                    req {outcome.headers["x-request-id"]}
                                </span>
                            )}
                        </div>

                        <div>
                            <p className="fg-label mb-1">Body</p>
                            <pre className="max-h-72 overflow-auto rounded-lg border border-border bg-canvas p-3 font-mono text-xs leading-relaxed text-ink">
                                {pretty(outcome.body)}
                            </pre>
                        </div>

                        <div>
                            <p className="fg-label mb-1">Headers</p>
                            <pre className="max-h-48 overflow-auto rounded-lg border border-border bg-canvas p-3 font-mono text-2xs leading-relaxed text-muted">
                                {Object.entries(outcome.headers)
                                .sort(([a], [b]) => a.localeCompare(b))
                                .map(([k, v]) => `${k}: ${v}`)
                                .join("\n") || "—"}
                            </pre>
                        </div>
                    </div>
                )}
            </Panel>
        </div>
    );
}

function pretty(raw: string): string {
    if (!raw) return "(empty body)";
    try {
        return JSON.stringify(JSON.parse(raw), null, 2);
    } catch {
        return raw;
    }
}
