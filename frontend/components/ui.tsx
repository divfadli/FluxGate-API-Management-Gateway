import type {ReactNode} from "react";

export function StatusDot({tone}: {tone: "ok" | "warn" | "danger" | "idle"}) {
    const color = tone === "ok" ? "bg-ok" : tone === "warn" ? "bg-warn" : tone === "danger" ? "bg-danger" : "bg-muted";
    return (
        <span
            aria-hidden
            className={`inline-block h-2 w-2 shrink-0 rounded-full ${color}`}
            style={{boxShadow: `0 0 8px currentColor`}}
        />
    );
}

export function Badge({
    children,
    tone = "idle",
    mono = true,
}: {
    children: ReactNode;
    tone?: "ok" | "warn" | "danger" | "idle" | "accent";
    mono?: boolean;
}) {
    const styles: Record<string, string> = {
        ok: "border-ok/40 text-ok bg-ok/10",
        warn: "border-warn/40 text-warn bg-warn/10",
        danger: "border-danger/40 text-danger bg-danger/10",
        accent: "border-accent/40 text-accent bg-accent/10",
        idle: "border-border text-muted bg-canvas/60",
    };
    return (
        <span
            className={`inline-flex items-center gap-1.5 rounded-md border px-1.5 py-0.5 text-2xs uppercase tracking-wider ${
                styles[tone]
            } ${mono ? "font-mono" : ""}`}
        >
            {children}
        </span>
    );
}

export function Panel({
    title,
    action,
    children,
    className = "",
    dense = false,
}: {
    title?: string;
    action?: ReactNode;
    children: ReactNode;
    className?: string;
    dense?: boolean;
}) {
    return (
        <section className={`fg-panel ${className}`}>
            {(title || action) && (
                <header className="flex items-center justify-between gap-3 border-b border-border px-4 py-3">
                    {title && <h2 className="text-2xs font-semibold uppercase tracking-widest text-muted">{title}</h2>}
                    {action}
                </header>
            )}
            <div className={dense ? "" : "p-4"}>{children}</div>
        </section>
    );
}

export function Metric({
    label,
    value,
    hint,
    tone = "idle",
    mono = true,
}: {
    label: string;
    value: ReactNode;
    hint?: ReactNode;
    tone?: "ok" | "warn" | "danger" | "idle" | "accent";
    mono?: boolean;
}) {
    const toneText: Record<string, string> = {
        ok: "text-ok",
        warn: "text-warn",
        danger: "text-danger",
        accent: "text-accent",
        idle: "text-ink",
    };
    return (
        <div className="fg-panel p-4">
            <div className="flex items-center justify-between">
                <span className="fg-label">{label}</span>
                <StatusDot tone={tone === "accent" ? "ok" : tone} />
            </div>
            <div className={`mt-2 text-2xl font-semibold tracking-tight ${mono ? "font-mono" : ""} ${toneText[tone]}`}>
                {value}
            </div>
            {hint && <div className="mt-1 text-2xs text-muted">{hint}</div>}
        </div>
    );
}

export function EmptyState({title, body, action}: {title: string; body: string; action?: ReactNode}) {
    return (
        <div className="flex flex-col items-center justify-center gap-3 rounded-lg border border-dashed border-border px-6 py-12 text-center">
            <p className="text-sm font-medium text-ink">{title}</p>
            <p className="max-w-md text-xs text-muted">{body}</p>
            {action}
        </div>
    );
}

export function ErrorState({message, onRetry}: {message: string; onRetry?: () => void}) {
    return (
        <div className="flex flex-col items-start gap-2 rounded-lg border border-danger/40 bg-danger/10 px-4 py-3">
            <p className="text-sm font-medium text-danger">Request failed</p>
            <p className="text-xs text-danger/90">{message}</p>
            {onRetry && (
                <button type="button" onClick={onRetry} className="fg-button mt-1">
                    Retry
                </button>
            )}
        </div>
    );
}

export function Skeleton({rows = 3}: {rows?: number}) {
    return (
        <div className="space-y-2" aria-busy="true" aria-live="polite">
            {Array.from({length: rows}).map((_, i) => (
                <div key={i} className="h-10 animate-pulse rounded-lg border border-border bg-raised/40" />
            ))}
        </div>
    );
}

export function Kv({k, v}: {k: string; v: ReactNode}) {
    return (
        <div className="flex items-baseline justify-between gap-3 border-b border-border/60 py-1.5 last:border-0">
            <span className="text-2xs uppercase tracking-wider text-muted">{k}</span>
            <span className="text-right font-mono text-xs text-ink">{v}</span>
        </div>
    );
}
