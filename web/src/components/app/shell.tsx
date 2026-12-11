import { cookies } from "next/headers";
import { eq } from "drizzle-orm";
import { db } from "@/lib/db";
import { member, organization } from "@/lib/db/schema";
import { SidebarInset, SidebarProvider } from "@/components/ui/sidebar";
import { AppSidebar, type NavOrg } from "./app-sidebar";
import { isSuperAdmin, requireUser, type Perms } from "@/server/session";

export async function Shell({ children, current }: { children: React.ReactNode; current?: { slug: string; name: string; perms: Perms; role: string } }) {
  const s = await requireUser();
  const superadmin = isSuperAdmin(s);
  const orgs: NavOrg[] = superadmin
    ? await db.select({ slug: organization.slug, name: organization.name }).from(organization).orderBy(organization.name)
    : await db
        .select({ slug: organization.slug, name: organization.name })
        .from(member)
        .innerJoin(organization, eq(organization.id, member.organizationId))
        .where(eq(member.userId, s.user.id))
        .orderBy(organization.name);
  const open = (await cookies()).get("sidebar_state")?.value !== "false";
  return (
    <SidebarProvider defaultOpen={open}>
      <AppSidebar
        orgs={orgs}
        current={current}
        user={{ name: s.user.name, email: s.user.email, image: s.user.image ?? null }}
        superadmin={superadmin}
      />
      <SidebarInset className="min-w-0">{children}</SidebarInset>
    </SidebarProvider>
  );
}
