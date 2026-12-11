import "server-only";
import { z } from "zod";
import { Forbidden } from "../session";

export type Result<T = object> = ({ ok: true } & T) | { ok: false; error: string };

export async function attempt<T extends object>(f: () => Promise<T>): Promise<Result<T>> {
  try {
    return { ok: true, ...(await f()) };
  } catch (e) {
    if (e instanceof Forbidden) return { ok: false, error: e.message };
    if (e instanceof z.ZodError) return { ok: false, error: e.issues.map((i) => `${i.path.join(".") || "input"}: ${i.message}`).join("; ") };
    // redirect()/notFound() must propagate
    if (e && typeof e === "object" && "digest" in e) throw e;
    const msg = e instanceof Error ? e.message : String(e);
    if (/duplicate key/.test(msg)) return { ok: false, error: "That name is already used." };
    return { ok: false, error: msg };
  }
}

export const slugify = (s: string) =>
  s.toLowerCase().trim().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40);
