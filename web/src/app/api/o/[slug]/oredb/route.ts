import { NextResponse, type NextRequest } from "next/server";
import { Forbidden, requirePerm } from "@/server/session";
import { getConnection, oredbConn, password } from "@/server/connections";
import { record } from "@/server/activity";
import { OREDB_BIN, cleanEnv, runToEnd, sseProcess } from "@/server/run";

/**
 * oredb from the browser console.
 *   GET ?cmd=wal-dump&connection=ID[&limit=N][&start=X/Y]   stream WAL records (SSE)
 *   GET ?cmd=mirror&connection=ID&table=public.t[&table=...] stream mirrored changes (SSE)
 *   GET ?cmd=explain&q=...                                    Assay plan (JSON)
 * The connection's password reaches oredb through PGPASSWORD, never the browser or argv.
 */
export async function GET(req: NextRequest, ctx: RouteContext<"/api/o/[slug]/oredb">) {
  const { slug } = await ctx.params;
  const q = req.nextUrl.searchParams;
  const cmd = q.get("cmd");
  try {
    if (cmd === "explain") {
      const org = await requirePerm(slug, "logs", "read");
      const r = await runToEnd(OREDB_BIN, ["assay", "explain", "-"], { input: q.get("q") ?? "", timeoutMs: 5000 });
      void org;
      return NextResponse.json(r.code === 0 ? { plan: r.stdout } : { error: r.stderr.trim() });
    }
    if (cmd !== "wal-dump" && cmd !== "mirror") return NextResponse.json({ error: "cmd must be wal-dump, mirror or explain" }, { status: 400 });
    const org = await requirePerm(slug, "connection", "use");
    if (!org.can("oredb", cmd === "mirror" ? "mirror" : "wal")) throw new Forbidden(`You need the oredb:${cmd === "mirror" ? "mirror" : "wal"} permission.`);
    const conn = await getConnection(org.org.id, q.get("connection") ?? "");
    if (!conn.replication) throw new Forbidden(`${conn.name} is not marked as accepting replication connections. An admin can enable it in Environments.`);
    const args = [cmd, "--conn", oredbConn(conn)];
    if (cmd === "wal-dump") {
      const limit = Math.min(Number(q.get("limit") ?? 200) || 200, 100_000);
      args.push("--limit", String(limit));
      const start = q.get("start");
      if (start) {
        if (!/^[0-9A-Fa-f]{1,8}\/[0-9A-Fa-f]{1,8}$/.test(start)) return NextResponse.json({ error: "start looks like 0/1A2B3C4D" }, { status: 400 });
        args.push("--start", start);
      }
    } else {
      const tables = q.getAll("table");
      if (!tables.length) return NextResponse.json({ error: "Name at least one table: mirror public.orders" }, { status: 400 });
      for (const t of tables) {
        if (!/^[A-Za-z_][A-Za-z0-9_$]*\.[A-Za-z_][A-Za-z0-9_$]*$/.test(t)) return NextResponse.json({ error: `Write tables as schema.table (got ${t})` }, { status: 400 });
        args.push("--table", t);
      }
    }
    const seconds = Math.min(Number(q.get("seconds") ?? 120) || 120, 900);
    const pw = password(conn);
    const text = `oredb ${cmd} ${args.slice(3).join(" ")}`.trim();
    return sseProcess(req, OREDB_BIN, args, {
      env: cleanEnv(pw ? { PGPASSWORD: pw } : {}),
      timeoutMs: seconds * 1000,
      prelude: [`${text}  on ${conn.name} (stops after ${seconds}s or when you press Stop)`],
      onDone: (d, lines) =>
        void record({ organizationId: org.org.id, userId: org.session.user.id, kind: "oredb", connectionId: conn.id, text, ok: d.code === 0 || d.timedOut || d.signal === "SIGKILL", rows: lines, ms: d.ms }),
    });
  } catch (e) {
    return NextResponse.json({ error: (e as Error).message }, { status: e instanceof Forbidden ? 403 : 400 });
  }
}
