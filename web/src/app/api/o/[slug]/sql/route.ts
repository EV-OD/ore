import { NextResponse, type NextRequest } from "next/server";
import { z } from "zod";
import { Forbidden, requirePerm } from "@/server/session";
import { getConnection, pgClient } from "@/server/connections";
import { record } from "@/server/activity";

const Body = z.object({ connectionId: z.string().min(1), sql: z.string().min(1).max(200_000) });
const MAX_ROWS = 2000;

export async function POST(req: NextRequest, ctx: RouteContext<"/api/o/[slug]/sql">) {
  const { slug } = await ctx.params;
  let org;
  try {
    org = await requirePerm(slug, "connection", "use");
    if (!org.can("query", "run")) throw new Forbidden("You need the query:run permission.");
  } catch (e) {
    return NextResponse.json({ error: (e as Error).message }, { status: 403 });
  }
  const parsed = Body.safeParse(await req.json().catch(() => null));
  if (!parsed.success) return NextResponse.json({ error: "Send {connectionId, sql}." }, { status: 400 });
  const { connectionId, sql } = parsed.data;
  const conn = await getConnection(org.org.id, connectionId).catch(() => null);
  if (!conn) return NextResponse.json({ error: "Connection not found." }, { status: 404 });
  const writable = !conn.readOnly && org.can("query", "write");
  const client = pgClient(conn);
  const t0 = Date.now();
  try {
    await client.connect();
    // read-only unless both the connection and the member allow writes
    if (!writable) await client.query("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY");
    const res = await client.query({ text: sql, rowMode: "array" });
    const results = (Array.isArray(res) ? res : [res]).map((r) => ({
      command: r.command,
      rowCount: r.rowCount,
      fields: (r.fields ?? []).map((f: { name: string; dataTypeID: number }) => ({ name: f.name, type: f.dataTypeID })),
      rows: (r.rows ?? []).slice(0, MAX_ROWS).map((row: unknown[]) =>
        row.map((v) => (v instanceof Date ? v.toISOString() : Buffer.isBuffer(v) ? `\\x${v.toString("hex")}` : typeof v === "bigint" ? String(v) : v)),
      ),
      truncated: (r.rows?.length ?? 0) > MAX_ROWS,
    }));
    const ms = Date.now() - t0;
    const rows = results.reduce((a, r) => a + (r.rowCount ?? 0), 0);
    await record({ organizationId: org.org.id, userId: org.session.user.id, kind: "sql", connectionId, text: sql, ok: true, rows, ms });
    return NextResponse.json({ results, ms, readOnly: !writable });
  } catch (e) {
    const err = e as Error & { position?: string; hint?: string; code?: string };
    await record({ organizationId: org.org.id, userId: org.session.user.id, kind: "sql", connectionId, text: sql, ok: false, ms: Date.now() - t0, error: err.message });
    let message = err.message;
    if (err.code === "25006") message += writable ? "" : " (this connection or your role is read-only)";
    return NextResponse.json({ error: message, position: err.position ? Number(err.position) : undefined, hint: err.hint }, { status: 400 });
  } finally {
    client.end().catch(() => {});
  }
}
