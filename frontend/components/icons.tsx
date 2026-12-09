/** Tiny inline icon set (no dependency, inherits currentColor). */

type Props = {className?: string};

const base = "h-4 w-4";

export function Check({className = base}: Props) {
    return (
        <svg viewBox="0 0 20 20" aria-hidden className={className} fill="none">
            <path
                d="M4 10.5l4 4 8-9"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                strokeLinejoin="round"
            />
        </svg>
    );
}

export function Copy({className = base}: Props) {
    return (
        <svg viewBox="0 0 20 20" aria-hidden className={className} fill="none">
            <rect x="7" y="7" width="9" height="9" rx="2" stroke="currentColor" strokeWidth="1.5" />
            <path d="M4 13V4h9" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
        </svg>
    );
}

export function TriangleAlert({className = base}: Props) {
    return (
        <svg viewBox="0 0 20 20" aria-hidden className={className} fill="none">
            <path d="M10 3l7 13H3L10 3z" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" />
            <path d="M10 8v4" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
            <circle cx="10" cy="14" r=".8" fill="currentColor" />
        </svg>
    );
}

export function Plus({className = base}: Props) {
    return (
        <svg viewBox="0 0 20 20" aria-hidden className={className} fill="none">
            <path d="M10 4v12M4 10h12" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
        </svg>
    );
}

export function Refresh({className = base}: Props) {
    return (
        <svg viewBox="0 0 20 20" aria-hidden className={className} fill="none">
            <path d="M16 10a6 6 0 1 1-6-6" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
            <path d="M16 4v4h-4" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
        </svg>
    );
}

export function Trash({className = base}: Props) {
    return (
        <svg viewBox="0 0 20 20" aria-hidden className={className} fill="none">
            <path d="M5 6h10l-1 11H6L5 6z" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" />
            <path d="M4 6h12" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
        </svg>
    );
}

export function Play({className = base}: Props) {
    return (
        <svg viewBox="0 0 20 20" aria-hidden className={className} fill="none">
            <path d="M6 4l9 6-9 6V4z" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" />
        </svg>
    );
}
