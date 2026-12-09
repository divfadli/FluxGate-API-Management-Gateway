"use client";

import {useCallback, useEffect, useMemo, useState} from "react";
import {api} from "@/lib/api";
import type {ApiDefinition, ApiKeyRecord, CreatedKey, Developer, Subscription} from "@/lib/api-types";
import {Field, Modal} from "@/components/modal";
import {KeyReveal} from "@/components/key-reveal";
import {Refresh, Trash} from "@/components/icons";
import {Badge, EmptyState, ErrorState, Panel, Skeleton} from "@/components/ui";

export default function DevelopersPage() {
    const [developers, setDevelopers] = useState<Developer[]>([]);
    const [apis, setApis] = useState<ApiDefinition[]>([]);
    const [keys, setKeys] = useState<ApiKeyRecord[]>([]);
    const [subscriptions, setSubscriptions] = useState<Subscription[]>([]);

    const [loading, setLoading] = useState(true);
    const [error, setError] = useState<string | null>(null);
    const [notice, setNotice] = useState<string | null>(null);

    const [devOpen, setDevOpen] = useState(false);
    const [keyOpen, setKeyOpen] = useState(false);
    const [revealed, setRevealed] = useState<{key: CreatedKey; rotated: boolean} | null>(null);

    const load = useCallback(async () => {
        try {
            const [devs, apiList, keyList, subs] = await Promise.all([
                api.developers(),
                api.apis(),
                api.keys(),
                api.subscriptions(),
            ]);
            setDevelopers(devs);
            setApis(apiList);
            setKeys(keyList);
            setSubscriptions(subs);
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

    const activeKeys = useMemo(() => keys.filter((k) => !k.revoked_at), [keys]);

    async function revoke(key: ApiKeyRecord) {
        if (!confirm(`Revoke key “${key.name}” (${key.key_prefix})? This takes effect immediately.`)) {
            return;
        }
        try {
            await api.revokeKey(key.id);
            setKeys((prev) => prev.map((k) => (k.id === key.id ? {...k, revoked_at: new Date().toISOString()} : k)));
            setNotice(`Key ${key.key_prefix} revoked. The gateway applies this in <1s.`);
        } catch (err) {
            setError(err instanceof Error ? err.message : "revocation failed");
        }
    }

    async function rotate(key: ApiKeyRecord) {
        try {
            const rotated = await api.rotateKey(key.id, `${key.name}-rotated`);
            setRevealed({key: rotated, rotated: true});
            await load();
        } catch (err) {
            setError(err instanceof Error ? err.message : "rotation failed");
        }
    }

    if (loading) return <Skeleton rows={6} />;

    return (
        <div className="space-y-5">
            <div className="flex flex-wrap items-end justify-between gap-3">
                <div>
                    <h1 className="text-lg font-semibold tracking-tight">Developers &amp; API keys</h1>
                    <p className="mt-1 text-xs text-muted">
                        Keys are hashed with HMAC-SHA256 + pepper. Only the prefix is ever stored or displayed.
                    </p>
                </div>
                <div className="flex items-center gap-2">
                    <button
                        type="button"
                        onClick={() => void load()}
                        className="fg-button gap-1.5"
                        aria-label="Refresh"
                    >
                        <Refresh className="h-3.5 w-3.5" />
                    </button>
                    <button type="button" onClick={() => setDevOpen(true)} className="fg-button">
                        New developer
                    </button>
                    <button
                        type="button"
                        onClick={() => setKeyOpen(true)}
                        disabled={developers.length === 0 || apis.length === 0}
                        className="fg-button-primary"
                    >
                        Create API key
                    </button>
                </div>
            </div>

            {error && <ErrorState message={error} onRetry={() => void load()} />}
            {notice && (
                <div className="rounded-lg border border-ok/40 bg-ok/10 px-4 py-2 text-xs text-ok">{notice}</div>
            )}

            <div className="grid grid-cols-1 gap-4 xl:grid-cols-[340px_1fr]">
                <Panel title={`Developers · ${developers.length}`} dense>
                    {developers.length === 0 ? (
                        <div className="p-4">
                            <EmptyState
                                title="No developers"
                                body="Register a developer before issuing API keys or subscriptions."
                                action={
                                    <button
                                        type="button"
                                        className="fg-button-primary"
                                        onClick={() => setDevOpen(true)}
                                    >
                                        Add developer
                                    </button>
                                }
                            />
                        </div>
                    ) : (
                        <ul className="divide-y divide-border/60">
                            {developers.map((d) => {
                                const keyCount = activeKeys.filter((k) => k.developer_id === d.id).length;
                                const subCount = subscriptions.filter((s) => s.developer_id === d.id).length;
                                return (
                                    <li key={d.id} className="flex items-center justify-between gap-2 px-4 py-2.5">
                                        <div className="min-w-0">
                                            <p className="truncate text-sm text-ink">{d.name}</p>
                                            <p className="truncate font-mono text-2xs text-muted">{d.email}</p>
                                        </div>
                                        <div className="flex shrink-0 gap-1">
                                            <span className="fg-chip">{keyCount} keys</span>
                                            <span className="fg-chip">{subCount} subs</span>
                                        </div>
                                    </li>
                                );
                            })}
                        </ul>
                    )}
                </Panel>

                <Panel title={`API keys · ${activeKeys.length} active`} dense>
                    {keys.length === 0 ? (
                        <div className="p-4">
                            <EmptyState
                                title="No API keys issued"
                                body="Issue a key for a developer and API. The secret is shown exactly once."
                            />
                        </div>
                    ) : (
                        <div className="overflow-x-auto">
                            <table className="w-full border-collapse text-sm">
                                <thead>
                                    <tr className="border-b border-border text-left text-2xs uppercase tracking-wider text-muted">
                                        <th className="px-4 py-2 font-medium">Prefix</th>
                                        <th className="px-4 py-2 font-medium">Developer</th>
                                        <th className="px-4 py-2 font-medium">API</th>
                                        <th className="px-4 py-2 font-medium">Limit</th>
                                        <th className="px-4 py-2 font-medium">State</th>
                                        <th className="px-4 py-2 font-medium">Actions</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {keys.map((k) => {
                                        const revoked = Boolean(k.revoked_at);
                                        const expired = k.expires_at
                                            ? new Date(k.expires_at).getTime() < Date.now()
                                            : false;
                                        return (
                                            <tr key={k.id} className="border-b border-border/50 last:border-0">
                                                <td className="px-4 py-2">
                                                    <code className="font-mono text-xs text-accent">
                                                        fg_live_{k.key_prefix}_••••••••
                                                    </code>
                                                    <div className="font-mono text-2xs text-muted">{k.name}</div>
                                                </td>
                                                <td className="px-4 py-2 text-xs text-ink">
                                                    {k.developer_name ?? "—"}
                                                </td>
                                                <td className="px-4 py-2 text-xs text-ink">{k.api_name ?? "—"}</td>
                                                <td className="px-4 py-2 font-mono text-2xs text-muted">
                                                    {k.rate_limit_rpm}/min
                                                </td>
                                                <td className="px-4 py-2">
                                                    {revoked ? (
                                                        <Badge tone="danger">revoked</Badge>
                                                    ) : expired ? (
                                                        <Badge tone="warn">expired</Badge>
                                                    ) : (
                                                        <Badge tone="ok">active</Badge>
                                                    )}
                                                </td>
                                                <td className="px-4 py-2">
                                                    <div className="flex gap-1.5">
                                                        {!revoked && (
                                                            <>
                                                                <button
                                                                    type="button"
                                                                    onClick={() => void rotate(k)}
                                                                    className="fg-button px-2 py-1 text-2xs"
                                                                >
                                                                    Rotate
                                                                </button>
                                                                <button
                                                                    type="button"
                                                                    onClick={() => void revoke(k)}
                                                                    className="fg-button-danger px-2 py-1 text-2xs gap-1"
                                                                >
                                                                    <Trash className="h-3 w-3" /> Revoke
                                                                </button>
                                                            </>
                                                        )}
                                                    </div>
                                                </td>
                                            </tr>
                                        );
                                    })}
                                </tbody>
                            </table>
                        </div>
                    )}
                </Panel>
            </div>

            <Panel title="Usage quotas">
                {subscriptions.length === 0 ? (
                    <EmptyState
                        title="No subscriptions"
                        body="Subscriptions map a developer to an API with a plan quota. The gateway enforces API-key rate limits; quota billing is a production feature."
                    />
                ) : (
                    <ul className="divide-y divide-border/60">
                        {subscriptions.map((s) => (
                            <li key={s.id} className="flex flex-wrap items-center justify-between gap-2 py-2">
                                <span className="text-xs text-ink">
                                    {s.api_name ?? s.api_id}{" "}
                                    <span className="font-mono text-2xs text-muted">· {s.api_version ?? "v1"}</span>
                                </span>
                                <span className="flex items-center gap-2 text-2xs text-muted">
                                    <Badge tone="idle">{s.plan}</Badge>
                                    <span className="font-mono">
                                        {s.monthly_quota === 0
                                            ? "unlimited"
                                            : `${s.monthly_quota.toLocaleString()} req/mo`}
                                    </span>
                                </span>
                            </li>
                        ))}
                    </ul>
                )}
            </Panel>

            {/* --- modals --- */}
            <CreateDeveloperModal
                open={devOpen}
                onClose={() => setDevOpen(false)}
                onCreated={(d) => {
                    setDevelopers((prev) => [d, ...prev]);
                    setDevOpen(false);
                    setNotice(`Developer “${d.name}” registered.`);
                }}
            />

            <CreateKeyModal
                open={keyOpen}
                onClose={() => setKeyOpen(false)}
                developers={developers}
                apis={apis}
                onCreated={(created) => {
                    setKeyOpen(false);
                    setRevealed({key: created, rotated: false});
                    void load();
                }}
            />

            <Modal
                open={revealed !== null}
                onClose={() => setRevealed(null)}
                title={revealed?.rotated ? "Key rotated" : "API key created"}
                description={
                    revealed
                        ? `Prefix fg_live_${revealed.key.key_prefix} · API ${revealed.key.record.api_name ?? ""}`
                        : undefined
                }
            >
                {revealed && (
                    <KeyReveal
                        value={revealed.key.key}
                        warning={revealed.key.warning}
                        onDone={() => setRevealed(null)}
                        onRotatedNote={revealed.rotated ? "The previous key is already revoked." : undefined}
                    />
                )}
            </Modal>
        </div>
    );
}

function CreateDeveloperModal({
    open,
    onClose,
    onCreated,
}: {
    open: boolean;
    onClose: () => void;
    onCreated: (d: Developer) => void;
}) {
    const [name, setName] = useState("");
    const [email, setEmail] = useState("");
    const [saving, setSaving] = useState(false);
    const [error, setError] = useState<string | null>(null);

    async function submit() {
        setSaving(true);
        setError(null);
        try {
            const created = await api.createDeveloper({name: name.trim(), email: email.trim()});
            onCreated(created);
            setName("");
            setEmail("");
        } catch (err) {
            setError(err instanceof Error ? err.message : "failed to create developer");
        } finally {
            setSaving(false);
        }
    }

    return (
        <Modal open={open} onClose={onClose} title="Register developer">
            <div className="space-y-3">
                <Field label="Name" htmlFor="dev-name">
                    <input
                        id="dev-name"
                        className="fg-input"
                        value={name}
                        onChange={(e) => setName(e.target.value)}
                        placeholder="Ada Lovelace"
                    />
                </Field>
                <Field label="Email" htmlFor="dev-email">
                    <input
                        id="dev-email"
                        type="email"
                        className="fg-input"
                        value={email}
                        onChange={(e) => setEmail(e.target.value)}
                        placeholder="ada@example.com"
                    />
                </Field>
                {error && <p className="text-xs text-danger">{error}</p>}
                <div className="flex justify-end gap-2 pt-1">
                    <button type="button" className="fg-button" onClick={onClose}>
                        Cancel
                    </button>
                    <button
                        type="button"
                        className="fg-button-primary"
                        onClick={() => void submit()}
                        disabled={saving || !name.trim() || !email.includes("@")}
                    >
                        {saving ? "Saving…" : "Register"}
                    </button>
                </div>
            </div>
        </Modal>
    );
}

function CreateKeyModal({
    open,
    onClose,
    developers,
    apis,
    onCreated,
}: {
    open: boolean;
    onClose: () => void;
    developers: Developer[];
    apis: ApiDefinition[];
    onCreated: (key: CreatedKey) => void;
}) {
    const [developerId, setDeveloperId] = useState(developers[0]?.id ?? "");
    const [apiId, setApiId] = useState(apis[0]?.id ?? "");
    const [name, setName] = useState("default");
    const [rpm, setRpm] = useState(60);
    const [expires, setExpires] = useState<number | "">("");
    const [scopes, setScopes] = useState("read");
    const [saving, setSaving] = useState(false);
    const [error, setError] = useState<string | null>(null);

    async function submit() {
        setSaving(true);
        setError(null);
        try {
            const created = await api.createKey({
                developer_id: developerId,
                api_id: apiId,
                name: name.trim() || "default",
                scopes: scopes
                .split(/[\s,]+/)
                .map((s) => s.trim())
                .filter(Boolean),
                rate_limit_rpm: rpm,
                expires_in_days: expires === "" ? null : Number(expires),
            });
            onCreated(created);
        } catch (err) {
            setError(err instanceof Error ? err.message : "failed to create key");
        } finally {
            setSaving(false);
        }
    }

    return (
        <Modal
            open={open}
            onClose={onClose}
            title="Create API key"
            description="The secret is generated with a CSPRNG and shown once."
        >
            <div className="space-y-3">
                <div className="grid grid-cols-2 gap-3">
                    <Field label="Developer" htmlFor="key-dev">
                        <select
                            id="key-dev"
                            className="fg-input"
                            value={developerId}
                            onChange={(e) => setDeveloperId(e.target.value)}
                        >
                            {developers.map((d) => (
                                <option key={d.id} value={d.id}>
                                    {d.name}
                                </option>
                            ))}
                        </select>
                    </Field>
                    <Field label="API" htmlFor="key-api">
                        <select
                            id="key-api"
                            className="fg-input"
                            value={apiId}
                            onChange={(e) => setApiId(e.target.value)}
                        >
                            {apis.map((a) => (
                                <option key={a.id} value={a.id}>
                                    {a.name} ({a.version})
                                </option>
                            ))}
                        </select>
                    </Field>
                </div>
                <div className="grid grid-cols-2 gap-3">
                    <Field label="Label" htmlFor="key-name">
                        <input
                            id="key-name"
                            className="fg-input"
                            value={name}
                            onChange={(e) => setName(e.target.value)}
                        />
                    </Field>
                    <Field label="Rate limit (req/min)" htmlFor="key-rpm">
                        <input
                            id="key-rpm"
                            type="number"
                            min={0}
                            className="fg-input"
                            value={rpm}
                            onChange={(e) => setRpm(Number(e.target.value))}
                        />
                    </Field>
                </div>
                <div className="grid grid-cols-2 gap-3">
                    <Field label="Scopes" htmlFor="key-scopes" hint="comma separated">
                        <input
                            id="key-scopes"
                            className="fg-input"
                            value={scopes}
                            onChange={(e) => setScopes(e.target.value)}
                        />
                    </Field>
                    <Field label="Expires in (days)" htmlFor="key-exp" hint="blank = never">
                        <input
                            id="key-exp"
                            type="number"
                            min={1}
                            className="fg-input"
                            value={expires}
                            onChange={(e) => setExpires(e.target.value === "" ? "" : Number(e.target.value))}
                        />
                    </Field>
                </div>
                {error && (
                    <p className="rounded-md border border-danger/40 bg-danger/10 px-2 py-1.5 text-xs text-danger">
                        {error}
                    </p>
                )}
                <div className="flex justify-end gap-2 pt-1">
                    <button type="button" className="fg-button" onClick={onClose}>
                        Cancel
                    </button>
                    <button
                        type="button"
                        className="fg-button-primary"
                        onClick={() => void submit()}
                        disabled={saving || !developerId || !apiId}
                    >
                        {saving ? "Issuing…" : "Issue key"}
                    </button>
                </div>
            </div>
        </Modal>
    );
}
