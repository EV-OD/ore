"use server";
import { z } from "zod";
import { count, eq } from "drizzle-orm";
import { redirect } from "next/navigation";
import { auth } from "@/lib/auth";
import { db } from "@/lib/db";
import { user } from "@/lib/db/schema";

export async function needsSetup() {
  const [{ n }] = await db.select({ n: count() }).from(user);
  return n === 0;
}

const First = z.object({ name: z.string().trim().min(1), email: z.email().trim().toLowerCase(), password: z.string().min(8) });

/** First run only: the first account becomes the super admin. */
export async function createFirstAdmin(_: unknown, form: FormData): Promise<{ error?: string }> {
  if (!(await needsSetup())) redirect("/login");
  const v = First.safeParse(Object.fromEntries(form));
  if (!v.success) return { error: v.error.issues.map((i) => `${String(i.path[0])}: ${i.message}`).join("; ") };
  // called on the server without a session: allowed by the admin plugin
  const r = await auth.api.createUser({ body: { email: v.data.email, name: v.data.name, password: v.data.password, role: "superadmin" } });
  await db.update(user).set({ role: "superadmin", emailVerified: true }).where(eq(user.id, r.user.id));
  redirect("/login?setup=1");
}
