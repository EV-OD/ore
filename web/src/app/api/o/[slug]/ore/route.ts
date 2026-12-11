import { NextResponse, type NextRequest } from "next/server";
import { z } from "zod";
import { requirePerm } from "@/server/session";
import { record } from "@/server/activity";
import { runToEnd, sseProcess } from "@/server/run";
import { OREC_BIN, TARGETS, materialize, oreEnv, orecArgs, parseDiagnostics, sandboxed } from "@/server/ore";

const Body = z.object({
  mode: z.enum(["check", "run", "asm", "expand"]),
  target: z.enum(TARGETS).default("arm-macos"),
  main: z.string().min(1),
  files: z.array(z.object({ path: z.string(), content: z.string().max(500_000) })).min(1).max(200),
});

/**
 * check: JSON {diagnostics}; asm/expand: JSON {text}; run: Server-Sent Events with the output.
 * Checking (compiling) is allowed to every member who can open the IDE; running needs ore:run.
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
  let ws;
  try {
    ws = await materialize(b.files);
  } catch (e) {
    return NextResponse.json({ error: (e as Error).message }, { status: 400 });
  }
  if (b.mode === "check") {
    try {
      const r = await runToEnd(OREC_BIN, orecArgs("asm", b.main, b.target, ws.dir), { env: oreEnv(), timeoutMs: 15_000, maxBytes: 1 });
      return NextResponse.json({ ok: r.code === 0, diagnostics: parseDiagnostics(r.stderr, ws.dir), ms: r.ms });
    } finally {
      void ws.cleanup();
    }
  }
  if (b.mode === "asm" || b.mode === "expand") {
    try {
      const r = await runToEnd(OREC_BIN, orecArgs(b.mode, b.main, b.target, ws.dir), { env: oreEnv(), timeoutMs: 15_000 });
      const strip = (t: string) => t.split(ws.dir + "/").join("");
      return NextResponse.json({ ok: r.code === 0, text: strip(r.stdout), diagnostics: parseDiagnostics(r.stderr, ws.dir), stderr: strip(r.stderr) });
    } finally {
      void ws.cleanup();
    }
  }
  let cmd = OREC_BIN;
  let args = orecArgs(b.mode, b.main, b.target, ws.dir);
  if (b.mode === "run") {
    try {
      [cmd, args] = sandboxed(ws.dir, cmd, args);
    } catch (e) {
      void ws.cleanup();
      return NextResponse.json({ error: (e as Error).message }, { status: 501 });
    }
  }
  const dir = ws.dir;
  return sseProcess(req, cmd, args, {
    env: oreEnv(),
    cwd: dir,
    timeoutMs: b.mode === "run" ? 30_000 : 15_000,
    prelude: b.mode === "run" ? [`orec run ${b.main} --target ${b.target}  (sandboxed: no network, 10 s limit)`] : [],
    onDone: (d) => {
      void ws.cleanup();
      if (b.mode === "run")
        void record({ organizationId: org.org.id, userId: org.session.user.id, kind: "ore", text: `orec run ${b.main} --target ${b.target}`, ok: d.code === 0, ms: d.ms });
    },
  });
}
