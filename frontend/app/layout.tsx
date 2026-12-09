import type {Metadata} from "next";
import Link from "next/link";
import "./globals.css";
import {NavLinks} from "@/components/nav-links";

export const metadata: Metadata = {
    title: "FluxGate — API Management & Gateway",
    description: "Local-first API gateway control plane: routing, policies, developer keys and live traffic.",
};

export default function RootLayout({children}: {children: React.ReactNode}) {
    return (
        <html lang="en">
            <body className="min-h-full">
                <div className="mx-auto flex min-h-screen w-full max-w-[1600px] flex-col px-4 pb-10 pt-4 md:px-8">
                    <header className="mb-6 flex flex-col gap-4 border-b border-border pb-4 md:flex-row md:items-center md:justify-between">
                        <Link href="/" className="flex items-center gap-3">
                            <span
                                aria-hidden
                                className="inline-block h-7 w-7 rounded-md bg-accent"
                                style={{boxShadow: "0 0 18px rgba(56,189,248,.45)"}}
                            />
                            <span className="flex flex-col leading-tight">
                                <span className="text-base font-semibold tracking-tight">FluxGate</span>
                                <span className="text-2xs uppercase tracking-widest text-muted">
                                    API Management &amp; Gateway
                                </span>
                            </span>
                        </Link>
                        <NavLinks />
                    </header>
                    <main className="flex-1">{children}</main>
                    <footer className="mt-10 flex items-center justify-between border-t border-border pt-4 text-2xs text-muted">
                        <span className="font-mono">local MVP · control :8081 · gateway :8080</span>
                        <span className="font-mono">never reuse local secrets in production</span>
                    </footer>
                </div>
            </body>
        </html>
    );
}
