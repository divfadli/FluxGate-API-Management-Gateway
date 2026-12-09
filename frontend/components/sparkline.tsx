"use client";

/**
 * Dependency-free SVG sparkline. Renders a filled area + line with a dashed
 * baseline so an empty/flat series still reads as "connected but idle".
 */
export function Sparkline({
    data,
    height = 56,
    label,
    tone = "#38bdf8",
}: {
    data: number[];
    height?: number;
    label: string;
    tone?: string;
}) {
    const width = 100;
    const max = Math.max(...data, 1);
    const points = data.length > 0 ? data : [0];
    const step = points.length > 1 ? width / (points.length - 1) : width;

    const coords = points.map((value, i) => {
        const x = i * step;
        const y = height - (value / max) * (height - 6) - 3;
        return `${x.toFixed(2)},${y.toFixed(2)}`;
    });

    const line = coords.join(" ");
    const area = `0,${height} ${line} ${width},${height}`;

    return (
        <svg
            role="img"
            aria-label={label}
            viewBox={`0 0 ${width} ${height}`}
            preserveAspectRatio="none"
            className="h-14 w-full"
        >
            <defs>
                <linearGradient id={`grad-${label.replace(/\W+/g, "")}`} x1="0" y1="0" x2="0" y2="1">
                    <stop offset="0%" stopColor={tone} stopOpacity="0.35" />
                    <stop offset="100%" stopColor={tone} stopOpacity="0" />
                </linearGradient>
            </defs>
            <line
                x1="0"
                y1={height - 3}
                x2={width}
                y2={height - 3}
                stroke="#243044"
                strokeWidth="1"
                strokeDasharray="2 2"
            />
            <polygon points={area} fill={`url(#grad-${label.replace(/\W+/g, "")})`} />
            <polyline
                points={line}
                fill="none"
                stroke={tone}
                strokeWidth="1.2"
                strokeLinejoin="round"
                strokeLinecap="round"
            />
        </svg>
    );
}
