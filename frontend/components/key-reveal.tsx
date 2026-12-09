"use client";

import {Check, Copy, TriangleAlert} from "@/components/icons";
import {useState} from "react";

/**
 * One-time secret reveal. Deliberately blocks accidental dismissal-by-click and
 * states clearly that the value cannot be recovered.
 */
export function KeyReveal({
    value,
    warning,
    onDone,
    onRotatedNote,
}: {
    value: string;
    warning: string;
    onDone: () => void;
    onRotatedNote?: string;
}) {
    const [copied, setCopied] = useState(false);
    const [acknowledged, setAcknowledged] = useState(false);

    async function copy() {
        try {
            await navigator.clipboard.writeText(value);
            setCopied(true);
        } catch {
            setCopied(false);
        }
    }

    return (
        <div className="space-y-4">
            <div className="flex items-start gap-3 rounded-lg border border-warn/40 bg-warn/10 px-3 py-2.5">
                <TriangleAlert className="mt-0.5 h-4 w-4 shrink-0 text-warn" />
                <p className="text-xs text-warn">
                    {warning}
                    {onRotatedNote ? ` ${onRotatedNote}` : ""}
                </p>
            </div>

            <div className="rounded-lg border border-border bg-canvas p-3">
                <div className="mb-2 flex items-center justify-between">
                    <span className="fg-label">API key</span>
                    <button type="button" onClick={copy} className="fg-button gap-1.5 px-2 py-1 text-2xs">
                        {copied ? (
                            <>
                                <Check className="h-3.5 w-3.5 text-ok" /> Copied
                            </>
                        ) : (
                            <>
                                <Copy className="h-3.5 w-3.5" /> Copy
                            </>
                        )}
                    </button>
                </div>
                <code
                    className="block break-all font-mono text-xs leading-relaxed text-accent"
                    data-testid="revealed-key"
                >
                    {value}
                </code>
            </div>

            <label className="flex items-start gap-2 text-xs text-muted">
                <input
                    type="checkbox"
                    checked={acknowledged}
                    onChange={(e) => setAcknowledged(e.target.checked)}
                    className="mt-0.5 h-4 w-4 accent-[#38bdf8]"
                />
                I have stored this key in a secure location.
            </label>

            <button type="button" disabled={!acknowledged} onClick={onDone} className="fg-button-primary w-full">
                Done
            </button>
        </div>
    );
}
