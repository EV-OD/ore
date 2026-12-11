import "server-only";
import { cache } from "react";
import { headers } from "next/headers";
import { redirect, notFound } from "next/navigation";
import { and, eq } from "drizzle-orm";
import { auth } from "@/lib/auth";
import { db } from "@/lib/db";
import { member, organization, organizationRole } from "@/lib/db/schema";
import { roles, statement, type Resource } from "@/lib/permissions";

export const getSession = cache(async () => auth.api.getSession({ headers: await headers() }));

export async function requireUser() {
  const s = await getSession();
  if (!s) redirect("/login");
  if (s.user.banned) redirect("/login?banned=1");
  return s;
}

export const isSuperAdmin = (s: { user: { role?: string | null } }) => s.user.role === "superadmin";

export async function requireSuperAdmin() {
  const s = await requireUser();
  if (!isSuperAdmin(s)) notFound();
  return s;
}

export type Perms = Partial<Record<Resource, string[]>>;

const everything = Object.fromEntries(Object.entries(statement).map(([k, v]) => [k, [...v]])) as Perms;

/** union of the permissions of every role a member has (built-in and custom) */
async function memberPerms(orgId: string, roleList: string): Promise<Perms> {
  const out: Record<string, Set<string>> = {};
  const add = (p: Record<string, readonly string[]>) => {
    for (const [k, v] of Object.entries(p)) for (const a of v) (out[k] ??= new Set()).add(a);
  };
  for (const r of roleList.split(",").map((x) => x.trim()).filter(Boolean)) {
    const builtin = roles[r as keyof typeof roles];
    if (builtin) {
      add(builtin.statements as Record<string, readonly string[]>);
      continue;
    }
    const [row] = await db
      .select()
      .from(organizationRole)
      .where(and(eq(organizationRole.organizationId, orgId), eq(organizationRole.role, r)));
    if (row) add(JSON.parse(row.permission) as Record<string, string[]>);
  }
  return Object.fromEntries(Object.entries(out).map(([k, v]) => [k, [...v]])) as Perms;
}

export const orgContext = cache(async (slug: string) => {
  const session = await requireUser();
  const [org] = await db.select().from(organization).where(eq(organization.slug, slug));
  if (!org) notFound();
  const [m] = await db.select().from(member).where(and(eq(member.organizationId, org.id), eq(member.userId, session.user.id)));
  const superadmin = isSuperAdmin(session);
  if (!m && !superadmin) notFound();
  const perms = superadmin ? everything : await memberPerms(org.id, m!.role);
  const can = (resource: Resource, action: string) => !!perms[resource]?.includes(action);
  return { session, org, member: m ?? null, role: m?.role ?? "superadmin", perms, can, superadmin };
});

export type OrgContext = Awaited<ReturnType<typeof orgContext>>;

export class Forbidden extends Error {}

/** for server actions and route handlers */
export async function requirePerm(slug: string, resource: Resource, action: string) {
  const ctx = await orgContext(slug);
  if (!ctx.can(resource, action)) throw new Forbidden(`You need the ${resource}:${action} permission in ${ctx.org.name}.`);
  return ctx;
}
