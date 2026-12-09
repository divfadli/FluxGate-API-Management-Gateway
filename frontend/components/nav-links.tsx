"use client";

import Link from "next/link";
import {usePathname} from "next/navigation";

const LINKS = [
    {href: "/", label: "Overview"},
    {href: "/apis", label: "API Catalog"},
    {href: "/developers", label: "Developers & Keys"},
    {href: "/playground", label: "Docs & Playground"},
];

export function NavLinks() {
    const pathname = usePathname();
    return (
        <nav aria-label="Primary" className="flex flex-wrap gap-1">
            {LINKS.map((link) => {
                const active = link.href === "/" ? pathname === "/" : pathname.startsWith(link.href);
                return (
                    <Link
                        key={link.href}
                        href={link.href}
                        aria-current={active ? "page" : undefined}
                        className={[
                            "rounded-lg px-3 py-2 text-sm transition-colors",
                            active
                                ? "bg-raised text-ink ring-1 ring-inset ring-accent/40"
                                : "text-muted hover:bg-raised/60 hover:text-ink",
                        ].join(" ")}
                    >
                        {link.label}
                    </Link>
                );
            })}
        </nav>
    );
}
