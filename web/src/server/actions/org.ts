"use server";
import { z } from "zod";
import { and, eq, inArray } from "drizzle-orm";
import { revalidatePath } from "next/cache";
import { auth } from "@/lib/auth";
import { db } from "@/lib/db";
import { activity, member, organization, organizationRole, user } from "@/lib/db/schema";
import { roles as builtinRoles, statement } from "@/lib/permissions";
import { orgContext, requirePerm } from "../session";
import { token } from "../crypto";
import { attempt } from "./util";

const RoleList = z.array(z.string().min(1)).min(1, "Pick at least one role");

async function knownRoles(orgId: string) {
  const custom = await db.select({ role: organizationRole.role }).from(organizationRole).where(eq(organizationRole.organizationId, orgId));
  return new Set([...Object.keys(builtinRoles), ...custom.map((c) => c.role)]);
}

async function checkRoles(orgId: string, list: string[], actorRole: string, superadmin: boolean) {
  const known = await knownRoles(orgId);
  for (const r of list) if (!known.has(r)) throw new Error(`Unknown role ${r}.`);
  if (list.includes("owner") && !superadmin && !actorRole.split(",").includes("owner"))
    throw new Error("Only an owner can make someone an owner.");
}

async function log(orgId: string, userId: string, text: string) {
  await db.insert(activity).values({ organizationId: orgId, userId, kind: "admin", text, ok: true });
}

/** Add someone by email. If they have no account yet, one is made and its password returned once. */
export async function addMember(slug: string, input: { email: string; name?: string; roles: string[] }) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "member", "create");
    const email = z.email().parse(input.email.trim().toLowerCase());
    const list = RoleList.parse(input.roles);
    await checkRoles(ctx.org.id, list, ctx.role, ctx.superadmin);
    let [u] = await db.select().from(user).where(eq(user.email, email));
    let generatedPassword: string | null = null;
    if (!u) {
      generatedPassword = token(12);
      // server-side call without a session (public sign-up stays closed)
      const r = await auth.api.createUser({ body: { email, password: generatedPassword, name: input.name?.trim() || email.split("@")[0], role: "user" } });
      [u] = await db.select().from(user).where(eq(user.id, r.user.id));
    }
    const [exists] = await db.select().from(member).where(and(eq(member.organizationId, ctx.org.id), eq(member.userId, u.id)));
    if (exists) throw new Error(`${email} is already a member.`);
    await auth.api.addMember({ body: { organizationId: ctx.org.id, userId: u.id, role: list as never } });
    await log(ctx.org.id, ctx.session.user.id, `added ${email} as ${list.join(", ")}`);
    revalidatePath(`/app/o/${slug}/members`);
    return { generatedPassword };
  });
}

export async function setMemberRoles(slug: string, memberId: string, roles: string[]) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "member", "update");
    const list = RoleList.parse(roles);
    await checkRoles(ctx.org.id, list, ctx.role, ctx.superadmin);
    const [m] = await db.select().from(member).where(and(eq(member.id, memberId), eq(member.organizationId, ctx.org.id)));
    if (!m) throw new Error("Member not found.");
    if (m.role.split(",").includes("owner") && !ctx.superadmin && !ctx.role.split(",").includes("owner"))
      throw new Error("Only an owner can change an owner's roles.");
    if (m.userId === ctx.session.user.id && !ctx.superadmin && !list.some((r) => r === "owner" || r === "admin"))
      throw new Error("You can't take away your own admin role. Ask another admin.");
    await db.update(member).set({ role: list.join(",") }).where(eq(member.id, memberId));
    await log(ctx.org.id, ctx.session.user.id, `set roles of member ${memberId} to ${list.join(", ")}`);
    revalidatePath(`/app/o/${slug}/members`);
    return {};
  });
}

export async function removeMember(slug: string, memberId: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "member", "delete");
    const [m] = await db.select().from(member).where(and(eq(member.id, memberId), eq(member.organizationId, ctx.org.id)));
    if (!m) throw new Error("Member not found.");
    if (m.userId === ctx.session.user.id) throw new Error("You can't remove yourself.");
    if (m.role.split(",").includes("owner") && !ctx.superadmin) throw new Error("Owners can only be removed by a super admin.");
    await db.delete(member).where(eq(member.id, memberId));
    await log(ctx.org.id, ctx.session.user.id, `removed member ${memberId}`);
    revalidatePath(`/app/o/${slug}/members`);
    return {};
  });
}

const RoleInput = z.object({
  name: z.string().trim().toLowerCase().regex(/^[a-z][a-z0-9-]{1,30}$/, "Use 2-31 lowercase letters, digits or dashes"),
  permission: z.record(z.string(), z.array(z.string())),
});

function cleanPermission(p: Record<string, string[]>) {
  const out: Record<string, string[]> = {};
  for (const [k, v] of Object.entries(p)) {
    const allowed = (statement as Record<string, readonly string[]>)[k];
    if (!allowed) throw new Error(`Unknown permission group ${k}.`);
    const acts = v.filter((a) => allowed.includes(a));
    if (acts.length) out[k] = acts;
  }
  return out;
}

/** Custom role with exactly the chosen permissions (stored where Better Auth's dynamic access control reads it). */
export async function saveRole(slug: string, input: z.input<typeof RoleInput>, existingId?: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "ac", existingId ? "update" : "create");
    const v = RoleInput.parse(input);
    if (v.name in builtinRoles) throw new Error(`${v.name} is a built-in role.`);
    const permission = JSON.stringify(cleanPermission(v.permission));
    if (existingId) {
      const [old] = await db.select().from(organizationRole).where(and(eq(organizationRole.id, existingId), eq(organizationRole.organizationId, ctx.org.id)));
      if (!old) throw new Error("Role not found.");
      await db.update(organizationRole).set({ role: v.name, permission, updatedAt: new Date() }).where(eq(organizationRole.id, existingId));
      if (old.role !== v.name) {
        const ms = await db.select().from(member).where(eq(member.organizationId, ctx.org.id));
        for (const m of ms) {
          const rs = m.role.split(",");
          if (rs.includes(old.role)) await db.update(member).set({ role: rs.map((r) => (r === old.role ? v.name : r)).join(",") }).where(eq(member.id, m.id));
        }
      }
    } else {
      await db.insert(organizationRole).values({ id: crypto.randomUUID(), organizationId: ctx.org.id, role: v.name, permission, createdAt: new Date() });
    }
    await log(ctx.org.id, ctx.session.user.id, `${existingId ? "updated" : "created"} role ${v.name}`);
    revalidatePath(`/app/o/${slug}/roles`);
    return {};
  });
}

export async function deleteRole(slug: string, id: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "ac", "delete");
    const [r] = await db.select().from(organizationRole).where(and(eq(organizationRole.id, id), eq(organizationRole.organizationId, ctx.org.id)));
    if (!r) throw new Error("Role not found.");
    const users = (await db.select().from(member).where(eq(member.organizationId, ctx.org.id))).filter((m) => m.role.split(",").includes(r.role));
    if (users.length) throw new Error(`${users.length} member(s) still have the ${r.role} role. Change their roles first.`);
    await db.delete(organizationRole).where(eq(organizationRole.id, id));
    revalidatePath(`/app/o/${slug}/roles`);
    return {};
  });
}

export async function updateOrganization(slug: string, input: { name: string }) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "organization", "update");
    const name = z.string().trim().min(2).max(80).parse(input.name);
    await db.update(organization).set({ name }).where(eq(organization.id, ctx.org.id));
    revalidatePath(`/app/o/${slug}`, "layout");
    return {};
  });
}

export async function membersOf(slug: string) {
  const ctx = await orgContext(slug);
  const ms = await db
    .select({ id: member.id, role: member.role, createdAt: member.createdAt, userId: user.id, name: user.name, email: user.email, image: user.image, banned: user.banned })
    .from(member)
    .innerJoin(user, eq(user.id, member.userId))
    .where(eq(member.organizationId, ctx.org.id))
    .orderBy(user.name);
  const custom = await db.select().from(organizationRole).where(eq(organizationRole.organizationId, ctx.org.id)).orderBy(organizationRole.role);
  return { ctx, members: ms, customRoles: custom };
}

export async function userNames(ids: string[]) {
  if (!ids.length) return new Map<string, string>();
  const rows = await db.select({ id: user.id, name: user.name }).from(user).where(inArray(user.id, ids));
  return new Map(rows.map((r) => [r.id, r.name]));
}
