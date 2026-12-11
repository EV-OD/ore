import { NextResponse, type NextRequest } from "next/server";
import { z } from "zod";
import { requirePerm } from "@/server/session";
import { record } from "@/server/activity";
import { getEngineInfo, jobToEnd, sseJob } from "@/server/engine";
import { orecJob, parseDiagnostics } from "@/server/ore";

const Body = z.object({
  mode: z.enum(["check", "run", "asm", "expand"]),
  target: z.string().regex(/^[a-z0-9-]+$/).optional(),
  main: z.string().min(1),
  files: z.array(z.object({ path: z.string(), content: z.string().max(500_000) })).min(1).max(200),
});

/**
 * check: JSON {diagnostics}; asm/expand: JSON {text}; run: Server-Sent Events with the output.
 * The Ore engine does the work: in this process in development, on the engine machine in production.
 */
export async function POST(req: NextRequest, ctx: RouteContext<"/api/o/[slug]/ore">) {
  const { slug } = await ctx.params;
  const parsed = Body.safeParse(await req.json().catch(() => null));
  if (!parsed.success) return NextResponse.json({ error: parsed.error.issues[0]?.message ?? "bad request" }, { status: 400 });
  const b = parsed.data;
  let org;
  try {
    org = await requirePerm(slug, "ore", "run");
  } catch (e) {
    return NextResponse.json({ error: (e as Error).message }, { status: 403 });
  }
  if (!b.files.some((f) => f.path === b.main)) return NextResponse.json({ error: `${b.main} is not in the workspace` }, { status: 400 });
  const info = await getEngineInfo();
  const target = b.target ?? info.defaultTarget;
  if (!info.targets.includes(target)) return NextResponse.json({ error: `The engine builds for ${info.targets.join(", ")}; not ${target}.` }, { status: 400 });

  let job;
  try {
    job = orecJob(b.mode === "check" ? "asm" : b.mode, b.main, target, b.files);
  } catch (e) {
    return NextResponse.json({ error: (e as Error).message }, { status: 400 });
  }
  if (b.mode !== "run") {
    try {
      const r = await jobToEnd(job);
      if (b.mode === "check") return NextResponse.json({ ok: r.code === 0, diagnostics: parseDiagnostics(r.stderr), ms: r.ms });
      return NextResponse.json({ ok: r.code === 0, text: r.stdout, diagnostics: parseDiagnostics(r.stderr), stderr: r.stderr });
    } catch (e) {
      return NextResponse.json({ error: (e as Error).message }, { status: 502 });
    }
  }
  if (info.sandbox === "unavailable") return NextResponse.json({ error: "The engine has no sandbox, so running programs is off." }, { status: 501 });
  return sseJob(req, job, {
    prelude: [`orec run ${b.main} --target ${target}  (sandboxed: no network, 10 s limit)`],
    onDone: (d) =>
      void record({ organizationId: org.org.id, userId: org.session.user.id, kind: "ore", text: `orec run ${b.main} --target ${target}`, ok: d.code === 0, ms: d.ms }),
  });
}
