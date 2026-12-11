import { NextResponse, type NextRequest } from "next/server";
import { requirePerm } from "@/server/session";
import { searchLogs, storeStats } from "@/server/logs";

/** GET ?since=1h&label=k=v&word=w&field=k=v&limit=200  (or ?stats=1) */
export async function GET(req: NextRequest, ctx: RouteContext<"/api/o/[slug]/logs">) {
  const { slug } = await ctx.params;
  try {
    const org = await requirePerm(slug, "logs", "read");
    const q = req.nextUrl.searchParams;
    if (q.get("stats")) return NextResponse.json(await storeStats(org.org.id));
    const r = await searchLogs(org.org.id, org.session.user.id, {
      since: q.get("since") || undefined,
      from: q.get("from") || undefined,
      to: q.get("to") || undefined,
      labels: q.getAll("label"),
      words: q.getAll("word"),
      fields: q.getAll("field"),
      limit: Number(q.get("limit") ?? 200),
    });
    return NextResponse.json(r);
  } catch (e) {
    return NextResponse.json({ error: (e as Error).message }, { status: 400 });
  }
}
