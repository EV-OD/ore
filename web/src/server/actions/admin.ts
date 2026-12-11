"use server";
import { z } from "zod";
import { eq, count } from "drizzle-orm";
import { revalidatePath } from "next/cache";
import { headers } from "next/headers";
import { auth } from "@/lib/auth";
import { db } from "@/lib/db";
import { member, organization, user } from "@/lib/db/schema";
import { requireSuperAdmin } from "../session";
import { token } from "../crypto";
import { attempt, slugify } from "./util";

const NewUser = z.object({
  name: z.string().trim().min(1).max(100),
  email: z.email().trim().toLowerCase(),
  password: z.string().min(8).max(200).optional().or(z.literal("")),
  superadmin: z.boolean().default(false),
});

/** Creates an account. Returns the password once when it was generated here. */
export async function createUser(input: z.input<typeof NewUser>) {
  return attempt(async () => {
    await requireSuperAdmin();
    const v = NewUser.parse(input);
    const pw = v.password || token(12);
    await auth.api.createUser({
      headers: await headers(),
      body: { email: v.email, name: v.name, password: pw, role: v.superadmin ? "superadmin" : "user" },
    });
    revalidatePath("/app/admin");
    return { generatedPassword: v.password ? null : pw };
  });
}

export async function setSiteRole(userId: string, superadmin: boolean) {
  return attempt(async () => {
    const s = await requireSuperAdmin();
    if (userId === s.user.id && !superadmin) throw new Error("You can't remove your own super admin role.");
    await auth.api.setRole({ headers: await headers(), body: { userId, role: superadmin ? "superadmin" : "user" } });
    revalidatePath("/app/admin");
    return {};
  });
}

export async function setBanned(userId: string, banned: boolean, reason?: string) {
  return attempt(async () => {
    const s = await requireSuperAdmin();
    if (userId === s.user.id) throw new Error("You can't ban yourself.");
    const h = await headers();
    if (banned) await auth.api.banUser({ headers: h, body: { userId, banReason: reason || undefined } });
    else await auth.api.unbanUser({ headers: h, body: { userId } });
    revalidatePath("/app/admin");
    return {};
  });
}

export async function resetPassword(userId: string) {
  return attempt(async () => {
    await requireSuperAdmin();
    const pw = token(12);
    await auth.api.setUserPassword({ headers: await headers(), body: { userId, newPassword: pw } });
    await auth.api.revokeUserSessions({ headers: await headers(), body: { userId } });
    return { generatedPassword: pw };
  });
}

export async function removeUser(userId: string) {
  return attempt(async () => {
    const s = await requireSuperAdmin();
    if (userId === s.user.id) throw new Error("You can't delete your own account here.");
    await auth.api.removeUser({ headers: await headers(), body: { userId } });
    revalidatePath("/app/admin");
    return {};
  });
}

const NewOrg = z.object({
  name: z.string().trim().min(2).max(80),
  slug: z.string().trim().optional(),
  adminUserId: z.string().min(1, "Choose who administers the organization"),
});

/** Super admin creates an organization and makes one person its admin. */
export async function createOrganization(input: z.input<typeof NewOrg>) {
  return attempt(async () => {
    await requireSuperAdmin();
    const v = NewOrg.parse(input);
    const slug = slugify(v.slug || v.name);
    if (!slug) throw new Error("Pick a name with letters or digits.");
    const [taken] = await db.select({ id: organization.id }).from(organization).where(eq(organization.slug, slug));
    if (taken) throw new Error(`The address /${slug} is taken.`);
    const org = await auth.api.createOrganization({ body: { name: v.name, slug, userId: v.adminUserId } });
    if (!org) throw new Error("Could not create the organization.");
    revalidatePath("/app", "layout");
    return { slug: org.slug };
  });
}

export async function deleteOrganization(orgId: string) {
  return attempt(async () => {
    await requireSuperAdmin();
    await db.delete(organization).where(eq(organization.id, orgId));
    revalidatePath("/app", "layout");
    return {};
  });
}

export async function siteOverview() {
  await requireSuperAdmin();
  const users = await db.select().from(user).orderBy(user.createdAt);
  const orgs = await db
    .select({ id: organization.id, name: organization.name, slug: organization.slug, createdAt: organization.createdAt, members: count(member.id) })
    .from(organization)
    .leftJoin(member, eq(member.organizationId, organization.id))
    .groupBy(organization.id)
    .orderBy(organization.name);
  return { users, orgs };
}
