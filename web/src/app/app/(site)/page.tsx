import Link from "next/link";
import { redirect } from "next/navigation";
import { eq } from "drizzle-orm";
import { db } from "@/lib/db";
import { member, organization } from "@/lib/db/schema";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { Button } from "@/components/ui/button";
import { isSuperAdmin, requireUser } from "@/server/session";

export default async function AppHome() {
  const s = await requireUser();
  const mine = await db
    .select({ slug: organization.slug })
    .from(member)
    .innerJoin(organization, eq(organization.id, member.organizationId))
    .where(eq(member.userId, s.user.id))
    .limit(1);
  if (mine[0]) redirect(`/app/o/${mine[0].slug}`);
  const admin = isSuperAdmin(s);
  return (
    <>
      <PageHeader title="Welcome" />
      <PageBody>
        <div className="max-w-xl py-16">
          <h2 className="text-2xl font-semibold">{admin ? "Create the first organization" : "You're not in an organization yet"}</h2>
          <p className="mt-2 text-muted-foreground">
            {admin
              ? "An organization holds environments, database connections, logs and Ore code. Choose who administers it; they can then add their team."
              : "Ask your organization's admin to add you. Once they do, it appears here."}
          </p>
          <div className="mt-6 flex gap-2">
            {admin && <Button render={<Link href="/app/admin?tab=orgs&new=1" />}>New organization</Button>}
            <Button variant="outline" render={<Link href="/docs" />}>Read the docs</Button>
          </div>
        </div>
      </PageBody>
    </>
  );
}
