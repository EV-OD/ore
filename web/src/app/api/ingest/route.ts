import { NextResponse, type NextRequest } from "next/server";
import { eq } from "drizzle-orm";
import { db } from "@/lib/db";
import { ingestKey } from "@/lib/db/schema";
import { sha256 } from "@/server/crypto";
import { ingestLines } from "@/server/logs";

/**
 * POST /api/ingest   Authorization: Bearer ohk_...
 * Body: JSON lines (application/x-ndjson) or a JSON array of events:
 *   {"time": "2026-12-11T10:00:00Z", "labels": {"service": "api"}, "msg": "...", "status": 500}
 */
export async function POST(req: NextRequest) {
  const key = req.headers.get("authorization")?.replace(/^Bearer\s+/i, "") ?? "";
  if (!key.startsWith("ohk_")) return NextResponse.json({ error: "Send an ingest key: Authorization: Bearer ohk_..." }, { status: 401 });
  const [k] = await db.select().from(ingestKey).where(eq(ingestKey.hash, sha256(key)));
  if (!k) return NextResponse.json({ error: "Unknown ingest key." }, { status: 401 });
  const text = await req.text();
  if (text.length > 50 << 20) return NextResponse.json({ error: "Send at most 50 MB per request." }, { status: 413 });
  let body = text;
  if (text.trimStart().startsWith("[")) {
    try {
      body = (JSON.parse(text) as unknown[]).map((e) => JSON.stringify(e)).join("\n");
    } catch {
      return NextResponse.json({ error: "The body starts with [ but is not a JSON array." }, { status: 400 });
    }
  }
  try {
    const r = await ingestLines(k.organizationId, body);
    await db.update(ingestKey).set({ lastUsedAt: new Date() }).where(eq(ingestKey.id, k.id));
    return NextResponse.json(r);
  } catch (e) {
    return NextResponse.json({ error: (e as Error).message }, { status: 400 });
  }
}
