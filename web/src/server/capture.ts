import "server-only";
import { isNotNull } from "drizzle-orm";
import { db } from "@/lib/db";
import { connection } from "@/lib/db/schema";
import { oredbConn, password } from "./connections";
import { engineCaptureStatus, engineSetCaptures, type CaptureSpec, type CaptureStatus } from "./engine";

/** The tables a connection captures, or [] when capture is off. */
export const captureTables = (c: { captureTables: string | null }) => (c.captureTables ? c.captureTables.split(",").filter(Boolean) : []);

/**
 * Send the engine every enabled capture. The engine starts, restarts or
 * stops processes to match, so this is safe to call any time: after a
 * setting changes, and every 30 s so an engine restart picks them up again.
 */
export async function syncCaptures(): Promise<CaptureStatus[]> {
  const rows = await db.select().from(connection).where(isNotNull(connection.captureTables));
  const specs: CaptureSpec[] = [];
  for (const c of rows) {
    const tables = captureTables(c);
    if (!c.replication || !tables.length) continue;
    let pw: string | undefined;
    try {
      pw = password(c);
    } catch {
      continue; // a password sealed with another key: the connection needs saving again
    }
    specs.push({ id: c.id, store: c.organizationId, conn: oredbConn(c), password: pw, tables, snapshot: c.captureSnapshot });
  }
  return engineSetCaptures(specs);
}

/** Capture status by connection id; empty when the engine can't be reached. */
export async function captureStatusById(): Promise<Record<string, CaptureStatus>> {
  try {
    return Object.fromEntries((await engineCaptureStatus()).map((s) => [s.id, s]));
  } catch {
    return {};
  }
}

let loop: NodeJS.Timeout | null = null;
/** Started once per server process (instrumentation.ts). */
export function startCaptureSync() {
  if (loop) return;
  const tick = () => syncCaptures().catch((e) => console.error(`capture sync: ${(e as Error).message}`));
  setTimeout(tick, 2000);
  loop = setInterval(tick, 30_000);
}
