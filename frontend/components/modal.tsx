"use client";

import {useEffect, useRef} from "react";
import type {ReactNode} from "react";

/** Accessible modal: focus trap-lite, Escape to close, scroll lock. */
export function Modal({
    open,
    onClose,
    title,
    description,
    children,
    width = "max-w-xl",
}: {
    open: boolean;
    onClose: () => void;
    title: string;
    description?: string;
    children: ReactNode;
    width?: string;
}) {
    const ref = useRef<HTMLDivElement>(null);

    useEffect(() => {
        if (!open) return;
        const onKey = (e: KeyboardEvent) => {
            if (e.key === "Escape") onClose();
        };
        document.addEventListener("keydown", onKey);
        const previous = document.body.style.overflow;
        document.body.style.overflow = "hidden";
        // Move focus into the dialog for screen readers & keyboard users.
        ref.current?.querySelector<HTMLElement>("input, button, select, textarea")?.focus();
        return () => {
            document.removeEventListener("keydown", onKey);
            document.body.style.overflow = previous;
        };
    }, [open, onClose]);

    if (!open) return null;

    return (
        <div
            className="fixed inset-0 z-50 flex items-start justify-center overflow-y-auto bg-canvas/80 p-4 backdrop-blur-sm"
            role="presentation"
            onMouseDown={(e) => {
                if (e.target === e.currentTarget) onClose();
            }}
        >
            <div
                ref={ref}
                role="dialog"
                aria-modal="true"
                aria-label={title}
                className={`mt-10 w-full ${width} rounded-xl border border-border bg-surface shadow-2xl`}
            >
                <header className="flex items-start justify-between gap-4 border-b border-border px-5 py-4">
                    <div>
                        <h2 className="text-sm font-semibold tracking-tight">{title}</h2>
                        {description && <p className="mt-1 text-xs text-muted">{description}</p>}
                    </div>
                    <button
                        type="button"
                        onClick={onClose}
                        aria-label="Close dialog"
                        className="rounded-md border border-border px-2 py-1 text-xs text-muted hover:text-ink"
                    >
                        Esc
                    </button>
                </header>
                <div className="px-5 py-4">{children}</div>
            </div>
        </div>
    );
}

export function Field({
    label,
    hint,
    children,
    htmlFor,
}: {
    label: string;
    hint?: ReactNode;
    children: ReactNode;
    htmlFor?: string;
}) {
    return (
        <div className="space-y-1.5">
            <label htmlFor={htmlFor} className="fg-label block">
                {label}
            </label>
            {children}
            {hint && <p className="text-2xs text-muted">{hint}</p>}
        </div>
    );
}

export function Toggle({
    checked,
    onChange,
    label,
    hint,
    disabled = false,
}: {
    checked: boolean;
    onChange: (next: boolean) => void;
    label: string;
    hint?: string;
    disabled?: boolean;
}) {
    return (
        <label
            className={`flex cursor-pointer items-start justify-between gap-3 rounded-lg border border-border bg-canvas/40 px-3 py-2 ${
                disabled ? "opacity-60" : "hover:border-accent/40"
            }`}
        >
            <span>
                <span className="block text-xs font-medium text-ink">{label}</span>
                {hint && <span className="mt-0.5 block text-2xs text-muted">{hint}</span>}
            </span>
            <input
                type="checkbox"
                role="switch"
                aria-checked={checked}
                checked={checked}
                disabled={disabled}
                onChange={(e) => onChange(e.target.checked)}
                className="mt-0.5 h-4 w-4 accent-[#38bdf8]"
            />
        </label>
    );
}
