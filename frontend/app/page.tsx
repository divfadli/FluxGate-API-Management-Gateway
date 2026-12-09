"use client";

import {useCallback, useEffect, useRef, useState} from "react";
import Link from "next/link";
import {api, scrapeMetrics, DATA_PLANE_URL} from "@/lib/api";
import type {ConfigStatus, Overview, RouteDefinition} from "@/lib/api-types";
import {Sparkline} from "@/components/sparkline";
import {Badge, EmptyState, ErrorState, Kv, Metric, Panel, Skeleton, StatusDot} from "@/components/ui";

interface Sample {
    t: number;
    rps: number;
    p95: number;
    errorRate: number;
}

const HISTORY = 40;

// Kept in sync with the data-plane histogram buckets (seconds).
const BUCKETS: Array<[number]> = [
    [0.0005],
    [0.001],
    [0.0025],
    [0.005],
    [0.01],
    [0.025],
    [0.05],
    [0.1],
    [0.25],
    [0.5],
    [1],
    [2.5],
    [5],
    [10],
];

/** Parse the raw histogram lines from /metrics into a bucket map. */
async function scrapeHistogram(): Promise<{
    total: number;
    buckets: Record<string, number>;
    p95: number;
}> {
    const res = await fetch(`${DATA_PLANE_URL}/metrics`, {cache: "no-store"});
    if (!res.ok) throw new Error(`metrics ${res.status}`);
    const text = await res.text();

    const buckets: Record<string, number> = {};
    let total = 0;
    let sum = 0;
    let count = 0;

    for (const line of text.split("\n")) {
        if (!line || line.startsWith("#")) continue;
        const isDuration = line.startsWith("fluxgate_http_request_duration_seconds");
        if (!isDuration) continue;

        const bucketMatch = /_bucket\{[^}]*le="([\d.]+)"[^}]*\}\s+([\d.eE+-]+)/.exec(line);
        if (bucketMatch) {
            buckets[`__bucket_${Number(bucketMatch[1])}`] = Number(bucketMatch[2]);
            continue;
        }
        const countMatch = /_count\{[^}]*\}\s+([\d.eE+-]+)/.exec(line);
        if (countMatch) count = Number(countMatch[1]);
        const sumMatch = /_sum\{[^}]*\}\s+([\d.eE+-]+)/.exec(line);
        if (sumMatch) sum = Number(sumMatch[1]);
    }
    total = count;
    // Linear interpolation inside the p95 bucket gives a realistic number instead
    // of snapping to a bucket edge (e.g. exactly 2.5 ms for anything in 2–5 ms).
    let p95 = 0;
    let previousUpper = 0;
    let previousCount = 0;
    for (const [upper] of BUCKETS) {
        const cumulative = buckets[`__bucket_${upper}`] ?? 0;
        if (count > 0 && cumulative >= count * 0.95) {
            const inBucket = cumulative - previousCount;
            const rankInside = inBucket > 0 ? (count * 0.95 - previousCount) / inBucket : 1;
            p95 = previousUpper + (upper - previousUpper) * Math.min(1, Math.max(0, rankInside));
            break;
        }
        previousUpper = upper;
        previousCount = cumulative;
    }
    if (!p95 && sum > 0 && count > 0) p95 = sum / count;
    return {total, buckets, p95};
}

export default function OverviewPage() {
    const [overview, setOverview] = useState<Overview | null>(null);
    const [status, setStatus] = useState<ConfigStatus | null>(null);
    const [routes, setRoutes] = useState<RouteDefinition[]>([]);
    const [samples, setSamples] = useState<Sample[]>([]);
    const [error, setError] = useState<string | null>(null);
    const [metricsError, setMetricsError] = useState<string | null>(null);
    const [loading, setLoading] = useState(true);
    const lastTotal = useRef<{total: number; at: number} | null>(null);

    const load = useCallback(async () => {
        try {
            const [ov, st, rt] = await Promise.all([api.overview(), api.configStatus(), api.routes()]);
            setOverview(ov);
            setStatus(st);
            setRoutes(rt);
            setError(null);
        } catch (err) {
            setError(err instanceof Error ? err.message : "unknown error");
        } finally {
            setLoading(false);
        }
    }, []);

    useEffect(() => {
        void load();
        const id = setInterval(load, 10_000);
        return () => clearInterval(id);
    }, [load]);

    // Sample the data plane every 3s for the live sparklines.
    useEffect(() => {
        let cancelled = false;
        const tick = async () => {
            try {
                const {total, p95} = await scrapeHistogram();
                const counters = await scrapeMetrics();
                if (cancelled) return;

                const now = Date.now();
                const prior = lastTotal.current;
                const elapsed = prior ? (now - prior.at) / 1000 : 0;
                const delta = prior ? Math.max(0, total - prior.total) : 0;
                const rps = elapsed > 0 ? delta / elapsed : 0;
                lastTotal.current = {total, at: now};

                const requests = counters["fluxgate_http_requests_total"] ?? 0;
                const errors5xx = counters["fluxgate_upstream_errors_total"] ?? 0;
                const errorRate = requests > 0 ? Math.min(100, (errors5xx / Math.max(requests, 1)) * 100) : 0;

                setSamples((prev) => [...prev, {t: now, rps, p95: p95 * 1000, errorRate}].slice(-HISTORY));
                setMetricsError(null);
            } catch (err) {
                if (!cancelled) {
                    setMetricsError(err instanceof Error ? err.message : "data plane unreachable");
                }
            }
        };
        void tick();
        const id = setInterval(tick, 3000);
        return () => {
            cancelled = true;
            clearInterval(id);
        };
    }, []);

    const latest = samples[samples.length - 1];
    const rpsSeries = samples.map((s) => s.rps);
    const p95Series = samples.map((s) => s.p95);
    const errSeries = samples.map((s) => s.errorRate);

    const published = status?.latest_version ?? 0;

    if (loading) {
        return (
            <div className="space-y-4">
                <Skeleton rows={2} />
                <Skeleton rows={4} />
            </div>
        );
    }

    if (error && !overview) {
        return <ErrorState message={error} onRetry={() => void load()} />;
    }

    return (
        <div className="space-y-6">
            <div className="flex flex-wrap items-end justify-between gap-3">
                <div>
                    <h1 className="text-lg font-semibold tracking-tight">Operations overview</h1>
                    <p className="mt-1 text-xs text-muted">
                        {overview?.tenant_name} · <span className="font-mono uppercase">{overview?.plan_tier}</span>{" "}
                        plan · gateway <span className="font-mono text-accent">{overview?.data_plane_url}</span>
                    </p>
                </div>
                <div className="flex items-center gap-2">
                    <Badge tone={published > 0 ? "ok" : "warn"}>
                        <StatusDot tone={published > 0 ? "ok" : "warn"} />
                        config v{published}
                    </Badge>
                    {overview?.stale_drafts ? (
                        <Badge tone="warn">unpublished drafts</Badge>
                    ) : (
                        <Badge tone="idle">in sync</Badge>
                    )}
                </div>
            </div>

            {metricsError && (
                <div className="rounded-lg border border-warn/40 bg-warn/10 px-4 py-2 text-xs text-warn">
                    Live metrics unavailable ({metricsError}). Gateway may be starting — the static numbers below come
                    from the control plane.
                </div>
            )}

            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-4">
                <div className="fg-panel p-4">
                    <div className="flex items-center justify-between">
                        <span className="fg-label">Requests / sec</span>
                        <StatusDot tone={latest && latest.rps > 0 ? "ok" : "idle"} />
                    </div>
                    <div className="mt-2 font-mono text-2xl font-semibold tracking-tight">
                        {(latest?.rps ?? 0).toFixed(1)}
                    </div>
                    <Sparkline data={rpsSeries} label="Requests per second" />
                </div>

                <div className="fg-panel p-4">
                    <div className="flex items-center justify-between">
                        <span className="fg-label">Latency p95</span>
                        <StatusDot
                            tone={!latest ? "idle" : latest.p95 < 50 ? "ok" : latest.p95 < 200 ? "warn" : "danger"}
                        />
                    </div>
                    <div className="mt-2 font-mono text-2xl font-semibold tracking-tight">
                        {(latest?.p95 ?? 0).toFixed(1)}
                        <span className="ml-1 text-sm text-muted">ms</span>
                    </div>
                    <Sparkline data={p95Series} label="p95 latency" tone="#34d399" />
                </div>

                <div className="fg-panel p-4">
                    <div className="flex items-center justify-between">
                        <span className="fg-label">Upstream error rate</span>
                        <StatusDot
                            tone={
                                !latest
                                    ? "idle"
                                    : latest.errorRate < 1
                                    ? "ok"
                                    : latest.errorRate < 5
                                    ? "warn"
                                    : "danger"
                            }
                        />
                    </div>
                    <div className="mt-2 font-mono text-2xl font-semibold tracking-tight">
                        {(latest?.errorRate ?? 0).toFixed(1)}
                        <span className="ml-1 text-sm text-muted">%</span>
                    </div>
                    <Sparkline data={errSeries} label="Error rate" tone="#f87171" />
                </div>

                <Metric
                    label="Active routes"
                    value={String(status?.route_count ?? routes.length)}
                    hint={overview ? `${overview.published_api_count}/${overview.api_count} APIs published` : undefined}
                    tone="accent"
                />
            </div>

            <div className="grid grid-cols-1 gap-4 lg:grid-cols-3">
                <Panel title="Route status" className="lg:col-span-2" dense>
                    {routes.length === 0 ? (
                        <div className="p-4">
                            <EmptyState
                                title="No routes configured"
                                body="Create an API and a route in the API Catalog, then publish the configuration so the gateway can serve traffic."
                                action={
                                    <Link href="/apis" className="fg-button-primary">
                                        Open API Catalog
                                    </Link>
                                }
                            />
                        </div>
                    ) : (
                        <div className="overflow-x-auto">
                            <table className="w-full border-collapse text-sm">
                                <thead>
                                    <tr className="border-b border-border text-left text-2xs uppercase tracking-wider text-muted">
                                        <th className="px-4 py-2 font-medium">Path prefix</th>
                                        <th className="px-4 py-2 font-medium">Methods</th>
                                        <th className="px-4 py-2 font-medium">Upstreams</th>
                                        <th className="px-4 py-2 font-medium">Policy</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {routes.map((r) => (
                                        <tr key={r.id} className="border-b border-border/50 last:border-0">
                                            <td className="px-4 py-2 font-mono text-xs text-accent">
                                                {r.path_pattern}
                                            </td>
                                            <td className="px-4 py-2">
                                                <div className="flex flex-wrap gap-1">
                                                    {r.methods.map((m) => (
                                                        <span key={m} className="fg-chip">
                                                            {m}
                                                        </span>
                                                    ))}
                                                </div>
                                            </td>
                                            <td className="px-4 py-2 font-mono text-2xs text-muted">
                                                {r.upstream_urls.length} target
                                                {r.upstream_urls.length === 1 ? "" : "s"} ·{" "}
                                                {r.lb_algorithm === "least_conn" ? "least-conn" : "round-robin"}
                                            </td>
                                            <td className="px-4 py-2">
                                                <div className="flex flex-wrap gap-1">
                                                    <span className="fg-chip">{r.policy_config.auth_mode}</span>
                                                    {r.policy_config.requests_per_minute > 0 && (
                                                        <span className="fg-chip">
                                                            {r.policy_config.requests_per_minute}/min
                                                        </span>
                                                    )}
                                                    {r.policy_config.circuit_breaker_enabled && (
                                                        <span className="fg-chip text-warn">circuit breaker</span>
                                                    )}
                                                </div>
                                            </td>
                                        </tr>
                                    ))}
                                </tbody>
                            </table>
                        </div>
                    )}
                </Panel>

                <div className="space-y-4">
                    <Panel title="Configuration">
                        <Kv k="Published version" v={published > 0 ? `v${published}` : "not published"} />
                        <Kv
                            k="Published at"
                            v={status?.published_at ? new Date(status.published_at).toLocaleString() : "—"}
                        />
                        <Kv k="Routes in snapshot" v={String(status?.route_count ?? 0)} />
                        <Kv k="Active keys" v={String(overview?.active_key_count ?? 0)} />
                        <Kv k="Developers" v={String(overview?.developer_count ?? 0)} />
                    </Panel>

                    <Panel title="Quick actions">
                        <div className="flex flex-col gap-2">
                            <Link href="/apis" className="fg-button w-full justify-start">
                                <span className="font-mono text-2xs text-muted">01</span>
                                Manage APIs &amp; policies
                            </Link>
                            <Link href="/developers" className="fg-button w-full justify-start">
                                <span className="font-mono text-2xs text-muted">02</span>
                                Issue developer API keys
                            </Link>
                            <Link href="/playground" className="fg-button w-full justify-start">
                                <span className="font-mono text-2xs text-muted">03</span>
                                Test the gateway live
                            </Link>
                        </div>
                    </Panel>
                </div>
            </div>
        </div>
    );
}
