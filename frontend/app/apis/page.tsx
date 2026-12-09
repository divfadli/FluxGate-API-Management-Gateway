"use client";

import {useCallback, useEffect, useMemo, useState} from "react";
import {api, ApiError} from "@/lib/api";
import {
    DEFAULT_POLICY,
    policyFromRoute,
    type ApiDefinition,
    type ConfigStatus,
    type RouteDefinition,
    type RoutePolicy,
} from "@/lib/api-types";
import {Field, Modal, Toggle} from "@/components/modal";
import {Plus, Refresh, Trash} from "@/components/icons";
import {Badge, EmptyState, ErrorState, Panel, Skeleton} from "@/components/ui";

type Draft = {
    name: string;
    slug: string;
    base_path: string;
    version: string;
    description: string;
};

const EMPTY_DRAFT: Draft = {
    name: "",
    slug: "",
    base_path: "/v1/",
    version: "v1",
    description: "",
};

function slugify(input: string): string {
    return input
    .toLowerCase()
    .trim()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

export default function ApiCatalogPage() {
    const [apis, setApis] = useState<ApiDefinition[]>([]);
    const [routes, setRoutes] = useState<RouteDefinition[]>([]);
    const [status, setStatus] = useState<ConfigStatus | null>(null);
    const [selectedId, setSelectedId] = useState<string | null>(null);

    const [loading, setLoading] = useState(true);
    const [error, setError] = useState<string | null>(null);
    const [banner, setBanner] = useState<string | null>(null);
    const [publishing, setPublishing] = useState(false);

    const [createOpen, setCreateOpen] = useState(false);
    const [draft, setDraft] = useState<Draft>(EMPTY_DRAFT);
    const [saving, setSaving] = useState(false);
    const [formError, setFormError] = useState<string | null>(null);

    const load = useCallback(async () => {
        try {
            const [list, allRoutes, st] = await Promise.all([api.apis(), api.routes(), api.configStatus()]);
            setApis(list);
            setRoutes(allRoutes);
            setStatus(st);
            setSelectedId((prev) => prev ?? list[0]?.id ?? null);
            setError(null);
        } catch (err) {
            setError(err instanceof Error ? err.message : "unknown error");
        } finally {
            setLoading(false);
        }
    }, []);

    useEffect(() => {
        void load();
    }, [load]);

    const selected = useMemo(() => apis.find((a) => a.id === selectedId) ?? null, [apis, selectedId]);
    const selectedRoutes = useMemo(() => routes.filter((r) => r.api_id === selectedId), [routes, selectedId]);

    async function createApi() {
        setSaving(true);
        setFormError(null);
        try {
            const created = await api.createApi({
                name: draft.name.trim(),
                slug: draft.slug || slugify(draft.name),
                base_path: draft.base_path.trim(),
                version: draft.version.trim() || "v1",
                description: draft.description.trim(),
            });
            setApis((prev) => [created, ...prev]);
            setSelectedId(created.id);
            setCreateOpen(false);
            setDraft(EMPTY_DRAFT);
            setBanner(`API “${created.name}” created as draft. Add a route, then publish.`);
        } catch (err) {
            setFormError(err instanceof Error ? err.message : "failed to create API");
        } finally {
            setSaving(false);
        }
    }

    async function setStatusFor(target: ApiDefinition, next: "draft" | "published" | "deprecated") {
        setBanner(null);
        try {
            const updated = await api.updateApi(target.id, {status: next});
            setApis((prev) => prev.map((a) => (a.id === updated.id ? updated : a)));
            setBanner(
                next === "published"
                    ? `“${updated.name}” marked published. Publish config to serve it.`
                    : `“${updated.name}” is now ${next}.`
            );
        } catch (err) {
            setError(err instanceof Error ? err.message : "failed to update API");
        }
    }

    async function removeApi(target: ApiDefinition) {
        if (!confirm(`Delete API “${target.name}” and all of its routes?`)) return;
        try {
            await api.deleteApi(target.id);
            setApis((prev) => prev.filter((a) => a.id !== target.id));
            setRoutes((prev) => prev.filter((r) => r.api_id !== target.id));
            if (selectedId === target.id) setSelectedId(null);
        } catch (err) {
            setError(err instanceof Error ? err.message : "failed to delete API");
        }
    }

    async function publish() {
        setPublishing(true);
        setBanner(null);
        try {
            const result = await api.publishConfig();
            setBanner(
                `Published config v${result.config_version} — ${result.routes} route(s), ${result.api_keys} key(s). The data plane applies it within ~1s.`
            );
            const st = await api.configStatus();
            setStatus(st);
        } catch (err) {
            setError(err instanceof Error ? err.message : "publish failed");
        } finally {
            setPublishing(false);
        }
    }

    if (loading) return <Skeleton rows={6} />;

    return (
        <div className="space-y-5">
            <div className="flex flex-wrap items-end justify-between gap-3">
                <div>
                    <h1 className="text-lg font-semibold tracking-tight">API catalog &amp; policies</h1>
                    <p className="mt-1 text-xs text-muted">
                        Draft changes are local until you publish a configuration version.
                    </p>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                    <Badge tone={status?.latest_version ? "ok" : "warn"}>live v{status?.latest_version ?? 0}</Badge>
                    {status?.stale_drafts && <Badge tone="warn">draft changes</Badge>}
                    <button
                        type="button"
                        onClick={() => void load()}
                        className="fg-button gap-1.5"
                        aria-label="Refresh"
                    >
                        <Refresh className="h-3.5 w-3.5" />
                    </button>
                    <button
                        type="button"
                        onClick={() => void publish()}
                        disabled={publishing}
                        className="fg-button-primary"
                    >
                        {publishing ? "Publishing…" : "Publish config"}
                    </button>
                </div>
            </div>

            {error && <ErrorState message={error} onRetry={() => void load()} />}
            {banner && (
                <div className="rounded-lg border border-ok/40 bg-ok/10 px-4 py-2 text-xs text-ok">{banner}</div>
            )}

            <div className="grid grid-cols-1 gap-4 xl:grid-cols-[380px_1fr]">
                <Panel
                    title={`APIs · ${apis.length}`}
                    dense
                    action={
                        <button
                            type="button"
                            onClick={() => {
                                setCreateOpen(true);
                                setFormError(null);
                            }}
                            className="fg-button gap-1.5 px-2 py-1 text-2xs"
                        >
                            <Plus className="h-3.5 w-3.5" /> New API
                        </button>
                    }
                >
                    {apis.length === 0 ? (
                        <div className="p-4">
                            <EmptyState
                                title="No APIs yet"
                                body="Register your first API definition. It starts as a draft so nothing is served until you publish."
                                action={
                                    <button
                                        type="button"
                                        className="fg-button-primary"
                                        onClick={() => setCreateOpen(true)}
                                    >
                                        Create API
                                    </button>
                                }
                            />
                        </div>
                    ) : (
                        <ul className="divide-y divide-border/60">
                            {apis.map((entry) => {
                                const active = entry.id === selectedId;
                                const routeCount = routes.filter((r) => r.api_id === entry.id).length;
                                return (
                                    <li key={entry.id}>
                                        <button
                                            type="button"
                                            onClick={() => setSelectedId(entry.id)}
                                            aria-current={active ? "true" : undefined}
                                            className={`flex w-full flex-col gap-1 px-4 py-3 text-left transition-colors ${
                                                active ? "bg-raised/60" : "hover:bg-raised/30"
                                            }`}
                                        >
                                            <div className="flex items-center justify-between gap-2">
                                                <span className="text-sm font-medium text-ink">{entry.name}</span>
                                                <Badge
                                                    tone={
                                                        entry.status === "published"
                                                            ? "ok"
                                                            : entry.status === "deprecated"
                                                            ? "danger"
                                                            : "warn"
                                                    }
                                                >
                                                    {entry.status}
                                                </Badge>
                                            </div>
                                            <div className="flex items-center gap-2 font-mono text-2xs text-muted">
                                                <span className="text-accent">{entry.base_path}</span>
                                                <span>·</span>
                                                <span>{entry.version}</span>
                                                <span>·</span>
                                                <span>
                                                    {routeCount} route{routeCount === 1 ? "" : "s"}
                                                </span>
                                            </div>
                                        </button>
                                    </li>
                                );
                            })}
                        </ul>
                    )}
                </Panel>

                {selected ? (
                    <ApiDetail
                        api={selected}
                        routes={selectedRoutes}
                        onStatusChange={(next) => void setStatusFor(selected, next)}
                        onDelete={() => void removeApi(selected)}
                        onRoutesChanged={(next) => {
                            setRoutes((prev) => [...prev.filter((r) => r.api_id !== selected.id), ...next]);
                        }}
                        onNotify={setBanner}
                    />
                ) : (
                    <Panel title="Select an API">
                        <EmptyState
                            title="Nothing selected"
                            body="Pick an API from the list to edit its routes and gateway policies."
                        />
                    </Panel>
                )}
            </div>

            <Modal
                open={createOpen}
                onClose={() => setCreateOpen(false)}
                title="Register API"
                description="The base path plus route prefixes form the public gateway prefix."
            >
                <div className="space-y-3">
                    <Field label="Name" htmlFor="api-name">
                        <input
                            id="api-name"
                            className="fg-input"
                            value={draft.name}
                            onChange={(e) =>
                                setDraft((d) => ({
                                    ...d,
                                    name: e.target.value,
                                    slug: d.slug || slugify(e.target.value),
                                }))
                            }
                            placeholder="Payments API"
                        />
                    </Field>
                    <div className="grid grid-cols-2 gap-3">
                        <Field label="Base path" htmlFor="api-path">
                            <input
                                id="api-path"
                                className="fg-input"
                                value={draft.base_path}
                                onChange={(e) => setDraft((d) => ({...d, base_path: e.target.value}))}
                                placeholder="/v1/payments"
                            />
                        </Field>
                        <Field label="Version" htmlFor="api-version">
                            <input
                                id="api-version"
                                className="fg-input"
                                value={draft.version}
                                onChange={(e) => setDraft((d) => ({...d, version: e.target.value}))}
                                placeholder="v1"
                            />
                        </Field>
                    </div>
                    <Field label="Slug" htmlFor="api-slug" hint="lowercase, dashes only">
                        <input
                            id="api-slug"
                            className="fg-input"
                            value={draft.slug}
                            onChange={(e) => setDraft((d) => ({...d, slug: slugify(e.target.value)}))}
                            placeholder="payments-api"
                        />
                    </Field>
                    <Field label="Description" htmlFor="api-desc">
                        <textarea
                            id="api-desc"
                            className="fg-input min-h-[72px]"
                            value={draft.description}
                            onChange={(e) => setDraft((d) => ({...d, description: e.target.value}))}
                            placeholder="What this API exposes and who consumes it."
                        />
                    </Field>

                    {formError && (
                        <p className="rounded-md border border-danger/40 bg-danger/10 px-2 py-1.5 text-xs text-danger">
                            {formError}
                        </p>
                    )}

                    <div className="flex justify-end gap-2 pt-1">
                        <button type="button" onClick={() => setCreateOpen(false)} className="fg-button">
                            Cancel
                        </button>
                        <button
                            type="button"
                            onClick={() => void createApi()}
                            disabled={saving || !draft.name.trim() || !draft.base_path.trim()}
                            className="fg-button-primary"
                        >
                            {saving ? "Creating…" : "Create API"}
                        </button>
                    </div>
                </div>
            </Modal>
        </div>
    );
}

// ---------------------------------------------------------------------------
// Detail + policy studio
// ---------------------------------------------------------------------------
function ApiDetail({
    api,
    routes,
    onStatusChange,
    onDelete,
    onRoutesChanged,
    onNotify,
}: {
    api: ApiDefinition;
    routes: RouteDefinition[];
    onStatusChange: (next: "draft" | "published" | "deprecated") => void;
    onDelete: () => void;
    onRoutesChanged: (next: RouteDefinition[]) => void;
    onNotify: (message: string | null) => void;
}) {
    const [routeOpen, setRouteOpen] = useState(false);

    return (
        <div className="space-y-4">
            <Panel>
                <div className="flex flex-wrap items-start justify-between gap-3">
                    <div>
                        <div className="flex items-center gap-2">
                            <h2 className="text-base font-semibold tracking-tight">{api.name}</h2>
                            <Badge
                                tone={
                                    api.status === "published" ? "ok" : api.status === "deprecated" ? "danger" : "warn"
                                }
                            >
                                {api.status}
                            </Badge>
                        </div>
                        <p className="mt-1 font-mono text-xs text-accent">
                            {api.base_path} <span className="text-muted">· {api.version}</span>
                        </p>
                        {api.description && <p className="mt-2 max-w-xl text-xs text-muted">{api.description}</p>}
                    </div>
                    <div className="flex flex-wrap items-center gap-2">
                        {api.status !== "published" && (
                            <button
                                type="button"
                                onClick={() => onStatusChange("published")}
                                className="fg-button-primary px-2.5 py-1.5 text-xs"
                            >
                                Mark published
                            </button>
                        )}
                        {api.status === "published" && (
                            <button
                                type="button"
                                onClick={() => onStatusChange("deprecated")}
                                className="fg-button px-2.5 py-1.5 text-xs"
                            >
                                Deprecate
                            </button>
                        )}
                        {api.status === "deprecated" && (
                            <button
                                type="button"
                                onClick={() => onStatusChange("draft")}
                                className="fg-button px-2.5 py-1.5 text-xs"
                            >
                                Return to draft
                            </button>
                        )}
                        <button
                            type="button"
                            onClick={onDelete}
                            className="fg-button-danger px-2.5 py-1.5 text-xs gap-1.5"
                        >
                            <Trash className="h-3.5 w-3.5" /> Delete
                        </button>
                    </div>
                </div>
            </Panel>

            <Panel
                title={`Routes · ${routes.length}`}
                dense
                action={
                    <button
                        type="button"
                        onClick={() => setRouteOpen(true)}
                        className="fg-button gap-1.5 px-2 py-1 text-2xs"
                    >
                        <Plus className="h-3.5 w-3.5" /> Add route
                    </button>
                }
            >
                {routes.length === 0 ? (
                    <div className="p-4">
                        <EmptyState
                            title="No routes on this API"
                            body="A route binds a path prefix + methods to upstream targets and gateway policies."
                            action={
                                <button type="button" className="fg-button-primary" onClick={() => setRouteOpen(true)}>
                                    Add first route
                                </button>
                            }
                        />
                    </div>
                ) : (
                    <ul className="divide-y divide-border/60">
                        {routes.map((route) => (
                            <RouteEditor
                                key={route.id}
                                route={route}
                                api={api}
                                onSaved={(updated) => {
                                    onRoutesChanged(routes.map((r) => (r.id === updated.id ? updated : r)));
                                    onNotify(`Route ${updated.path_pattern} saved. Publish config to apply it live.`);
                                }}
                                onDeleted={() => {
                                    onRoutesChanged(routes.filter((r) => r.id !== route.id));
                                    onNotify(`Route ${route.path_pattern} deleted (draft).`);
                                }}
                            />
                        ))}
                    </ul>
                )}
            </Panel>

            <CreateRouteModal
                open={routeOpen}
                onClose={() => setRouteOpen(false)}
                api={api}
                onCreated={(created) => {
                    onRoutesChanged([...routes, created]);
                    setRouteOpen(false);
                    onNotify(`Route ${created.path_pattern} created. Publish config to serve it.`);
                }}
            />
        </div>
    );
}

function CreateRouteModal({
    open,
    onClose,
    api: apiDef,
    onCreated,
}: {
    open: boolean;
    onClose: () => void;
    api: ApiDefinition;
    onCreated: (route: RouteDefinition) => void;
}) {
    const [pathPattern, setPathPattern] = useState("");
    const [methods, setMethods] = useState<string[]>(["GET"]);
    const [upstreams, setUpstreams] = useState("");
    const [lb, setLb] = useState<"round_robin" | "least_conn">("round_robin");
    const [policy, setPolicy] = useState<RoutePolicy>({...DEFAULT_POLICY});
    const [saving, setSaving] = useState(false);
    const [error, setError] = useState<string | null>(null);

    const allMethods = ["GET", "POST", "PUT", "PATCH", "DELETE"];

    async function submit() {
        setSaving(true);
        setError(null);
        try {
            const created = await api.createRoute(apiDef.id, {
                path_pattern: pathPattern || "/",
                methods,
                upstream_urls: upstreams
                .split(/[\s,]+/)
                .map((s) => s.trim())
                .filter(Boolean),
                lb_algorithm: lb,
                policy,
            });
            onCreated(created);
            setPathPattern("");
            setUpstreams("");
            setPolicy({...DEFAULT_POLICY});
        } catch (err) {
            setError(err instanceof Error ? err.message : "failed to create route");
        } finally {
            setSaving(false);
        }
    }

    const effectivePrefix = `${apiDef.base_path.replace(/\/$/, "")}${
        pathPattern && pathPattern !== "/" ? "/" + pathPattern.replace(/^\//, "") : ""
    }`;

    return (
        <Modal
            open={open}
            onClose={onClose}
            title="Add route"
            description="Routes are matched on longest path prefix and HTTP method."
            width="max-w-2xl"
        >
            <div className="space-y-4">
                <div className="grid grid-cols-2 gap-3">
                    <Field
                        label="Path pattern"
                        htmlFor="route-path"
                        hint={
                            <>
                                Effective prefix: <span className="font-mono text-accent">{effectivePrefix}</span>
                            </>
                        }
                    >
                        <input
                            id="route-path"
                            className="fg-input"
                            value={pathPattern}
                            onChange={(e) => setPathPattern(e.target.value)}
                            placeholder="charges"
                        />
                    </Field>
                    <Field label="Load balancing" htmlFor="route-lb">
                        <select
                            id="route-lb"
                            className="fg-input"
                            value={lb}
                            onChange={(e) => setLb(e.target.value as "round_robin" | "least_conn")}
                        >
                            <option value="round_robin">Round-robin</option>
                            <option value="least_conn">Least connections</option>
                        </select>
                    </Field>
                </div>

                <Field label="Methods">
                    <div className="flex flex-wrap gap-1.5">
                        {allMethods.map((m) => {
                            const on = methods.includes(m);
                            return (
                                <button
                                    key={m}
                                    type="button"
                                    aria-pressed={on}
                                    onClick={() =>
                                        setMethods((prev) => (on ? prev.filter((x) => x !== m) : [...prev, m]))
                                    }
                                    className={`rounded-md border px-2 py-1 font-mono text-2xs transition-colors ${
                                        on
                                            ? "border-accent/50 bg-accent/10 text-accent"
                                            : "border-border text-muted hover:text-ink"
                                    }`}
                                >
                                    {m}
                                </button>
                            );
                        })}
                    </div>
                </Field>

                <Field
                    label="Upstream URLs"
                    htmlFor="route-upstreams"
                    hint="Comma or space separated. Local mode permits loopback targets."
                >
                    <input
                        id="route-upstreams"
                        className="fg-input"
                        value={upstreams}
                        onChange={(e) => setUpstreams(e.target.value)}
                        placeholder="http://mock-upstream-1:9001, http://mock-upstream-2:9002"
                    />
                </Field>

                <PolicyFields policy={policy} onChange={setPolicy} />

                {error && (
                    <p className="rounded-md border border-danger/40 bg-danger/10 px-2 py-1.5 text-xs text-danger">
                        {error}
                    </p>
                )}

                <div className="flex justify-end gap-2">
                    <button type="button" onClick={onClose} className="fg-button">
                        Cancel
                    </button>
                    <button
                        type="button"
                        onClick={() => void submit()}
                        disabled={saving || methods.length === 0 || !upstreams.trim()}
                        className="fg-button-primary"
                    >
                        {saving ? "Creating…" : "Create route"}
                    </button>
                </div>
            </div>
        </Modal>
    );
}

function RouteEditor({
    route,
    onSaved,
    onDeleted,
}: {
    route: RouteDefinition;
    api: ApiDefinition;
    onSaved: (next: RouteDefinition) => void;
    onDeleted: () => void;
}) {
    const [open, setOpen] = useState(false);
    const [policy, setPolicy] = useState<RoutePolicy>(policyFromRoute(route));
    const [saving, setSaving] = useState(false);
    const [error, setError] = useState<string | null>(null);

    async function save() {
        setSaving(true);
        setError(null);
        try {
            const updated = await api.updateRoute(route.id, {policy});
            onSaved(updated);
            setOpen(false);
        } catch (err) {
            setError(err instanceof Error ? err.message : "failed to save route");
        } finally {
            setSaving(false);
        }
    }

    async function remove() {
        if (!confirm(`Delete route ${route.path_pattern}?`)) return;
        try {
            await api.deleteRoute(route.id);
            onDeleted();
        } catch (err) {
            setError(err instanceof Error ? err.message : "failed to delete route");
        }
    }

    const active =
        policy.requests_per_minute > 0 ||
        policy.auth_mode !== "none" ||
        policy.circuit_breaker_enabled ||
        policy.cache_enabled ||
        policy.ip_denylist.length > 0;

    return (
        <li className="px-4 py-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
                <button
                    type="button"
                    onClick={() => setOpen((v) => !v)}
                    aria-expanded={open}
                    className="flex flex-1 flex-col items-start gap-1 text-left"
                >
                    <span className="font-mono text-xs text-accent">{route.path_pattern}</span>
                    <span className="flex flex-wrap items-center gap-1">
                        {route.methods.map((m) => (
                            <span key={m} className="fg-chip">
                                {m}
                            </span>
                        ))}
                        <span className="fg-chip">{route.lb_algorithm}</span>
                        <span className={`fg-chip ${active ? "text-ok" : ""}`}>{policy.auth_mode}</span>
                        {policy.requests_per_minute > 0 && (
                            <span className="fg-chip">{policy.requests_per_minute}/min</span>
                        )}
                        {policy.circuit_breaker_enabled && <span className="fg-chip text-warn">circuit breaker</span>}
                        {policy.cache_enabled && <span className="fg-chip text-warn">cache</span>}
                    </span>
                </button>
                <div className="flex items-center gap-2">
                    <button type="button" onClick={() => setOpen((v) => !v)} className="fg-button px-2 py-1 text-2xs">
                        {open ? "Hide policy" : "Edit policy"}
                    </button>
                    <button
                        type="button"
                        onClick={() => void remove()}
                        className="fg-button-danger px-2 py-1 text-2xs"
                        aria-label={`Delete route ${route.path_pattern}`}
                    >
                        <Trash className="h-3.5 w-3.5" />
                    </button>
                </div>
            </div>

            <p className="mt-1.5 font-mono text-2xs text-muted">→ {route.upstream_urls.join(" · ")}</p>

            {open && (
                <div className="mt-3 space-y-3 rounded-lg border border-border bg-canvas/40 p-3">
                    <PolicyFields policy={policy} onChange={setPolicy} compact />
                    {error && <p className="text-xs text-danger">{error}</p>}
                    <div className="flex justify-end gap-2">
                        <button type="button" className="fg-button px-2.5 py-1 text-xs" onClick={() => setOpen(false)}>
                            Cancel
                        </button>
                        <button
                            type="button"
                            className="fg-button-primary px-2.5 py-1 text-xs"
                            onClick={() => void save()}
                            disabled={saving}
                        >
                            {saving ? "Saving…" : "Save policy"}
                        </button>
                    </div>
                </div>
            )}
        </li>
    );
}

/** Shared policy editor used by create + edit. */
function PolicyFields({
    policy,
    onChange,
    compact = false,
}: {
    policy: RoutePolicy;
    onChange: (next: RoutePolicy) => void;
    compact?: boolean;
}) {
    function patch(update: Partial<RoutePolicy>) {
        onChange({...policy, ...update});
    }

    return (
        <div className={compact ? "space-y-3" : "space-y-4"}>
            <div className="grid grid-cols-2 gap-3">
                <Field label="Auth mode" htmlFor={`auth-${policy.auth_mode}`}>
                    <select
                        id={`auth-${policy.auth_mode}`}
                        className="fg-input"
                        value={policy.auth_mode}
                        onChange={(e) => patch({auth_mode: e.target.value as RoutePolicy["auth_mode"]})}
                    >
                        <option value="none">None (public)</option>
                        <option value="api_key">API key</option>
                        <option value="jwt">JWT bearer</option>
                        <option value="api_key_or_jwt">API key or JWT</option>
                    </select>
                </Field>
                <Field label="Rate limit (req/min)" htmlFor="rl-rpm" hint="0 disables the limiter for this route.">
                    <input
                        id="rl-rpm"
                        type="number"
                        min={0}
                        className="fg-input"
                        value={policy.requests_per_minute}
                        onChange={(e) => patch({requests_per_minute: Number(e.target.value)})}
                    />
                </Field>
            </div>

            <div className="grid gap-2 sm:grid-cols-2">
                <Toggle
                    label="Circuit breaker"
                    hint="Open after repeated upstream 5xx / timeouts."
                    checked={policy.circuit_breaker_enabled}
                    onChange={(v) => patch({circuit_breaker_enabled: v})}
                />
                <Toggle
                    label="Response cache (GET)"
                    hint="Redis cache namespaced by tenant + route."
                    checked={policy.cache_enabled}
                    onChange={(v) => patch({cache_enabled: v})}
                />
                <Toggle
                    label="Fail closed"
                    hint="Reject requests when Redis is unreachable."
                    checked={policy.fail_closed}
                    onChange={(v) => patch({fail_closed: v})}
                />
                <Toggle
                    label="Strip path prefix"
                    hint="Remove the matched prefix before forwarding."
                    checked={policy.strip_prefix}
                    onChange={(v) => patch({strip_prefix: v})}
                />
            </div>

            <div className="grid grid-cols-2 gap-3">
                <Field label="IP denylist" htmlFor="ip-deny" hint="CIDR or IP, comma separated">
                    <input
                        id="ip-deny"
                        className="fg-input"
                        value={policy.ip_denylist.join(", ")}
                        onChange={(e) =>
                            patch({
                                ip_denylist: e.target.value
                                .split(/[\s,]+/)
                                .map((s) => s.trim())
                                .filter(Boolean),
                            })
                        }
                        placeholder="198.51.100.0/24"
                    />
                </Field>
                <Field label="IP allowlist" htmlFor="ip-allow" hint="Empty = allow all">
                    <input
                        id="ip-allow"
                        className="fg-input"
                        value={policy.ip_allowlist.join(", ")}
                        onChange={(e) =>
                            patch({
                                ip_allowlist: e.target.value
                                .split(/[\s,]+/)
                                .map((s) => s.trim())
                                .filter(Boolean),
                            })
                        }
                        placeholder="203.0.113.0/24"
                    />
                </Field>
            </div>

            {policy.circuit_breaker_enabled && (
                <div className="grid grid-cols-2 gap-3">
                    <Field label="Failure threshold" htmlFor="cb-threshold">
                        <input
                            id="cb-threshold"
                            type="number"
                            min={1}
                            className="fg-input"
                            value={policy.cb_failure_threshold}
                            onChange={(e) => patch({cb_failure_threshold: Number(e.target.value)})}
                        />
                    </Field>
                    <Field label="Cooldown (s)" htmlFor="cb-cooldown">
                        <input
                            id="cb-cooldown"
                            type="number"
                            min={1}
                            className="fg-input"
                            value={policy.cb_cooldown_seconds}
                            onChange={(e) => patch({cb_cooldown_seconds: Number(e.target.value)})}
                        />
                    </Field>
                </div>
            )}

            {policy.cache_enabled && (
                <Field label="Cache TTL (s)" htmlFor="cache-ttl">
                    <input
                        id="cache-ttl"
                        type="number"
                        min={1}
                        className="fg-input"
                        value={policy.cache_ttl_seconds}
                        onChange={(e) => patch({cache_ttl_seconds: Number(e.target.value)})}
                    />
                </Field>
            )}
        </div>
    );
}
