import {NextResponse} from "next/server";

/**
 * Local dev convenience: proxy `/api/v1/*` to the control plane so the UI also
 * works without CORS when accessed from a different host alias.
 * The typed client talks to NEXT_PUBLIC_CONTROL_PLANE_URL directly by default.
 */
export async function GET() {
    return NextResponse.json({ok: true, hint: "use NEXT_PUBLIC_CONTROL_PLANE_URL"});
}
