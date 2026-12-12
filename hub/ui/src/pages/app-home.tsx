import { useEffect } from "react";
import { Link, useRouter } from "@/lib/next";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { Button } from "@/components/ui/button";
import { useMe } from "@/lib/session";

export default function AppHome() {
  const me = useMe();
  const router = useRouter();
  const first = me.orgs[0]?.slug;
  useEffect(() => {
    document.title = "Ore Hub";
  }, []);
  useEffect(() => {
    if (first) router.replace(`/app/o/${first}`);
  }, [first]);
  if (first) return null;
  const admin = me.user.superadmin;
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
