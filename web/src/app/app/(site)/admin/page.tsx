import { PageBody, PageHeader } from "@/components/app/page-header";
import { siteOverview } from "@/server/actions/admin";
import { requireSuperAdmin } from "@/server/session";
import { Admin } from "./admin";

export const metadata = { title: "Users & organizations" };

export default async function AdminPage(props: PageProps<"/app/admin">) {
  const s = await requireSuperAdmin();
  const sp = await props.searchParams;
  const { users, orgs } = await siteOverview();
  return (
    <>
      <PageHeader title="Users & organizations" description="Super admin: every account and organization on this Ore Hub." />
      <PageBody>
        <Admin
          me={s.user.id}
          tab={sp.tab === "orgs" ? "orgs" : "users"}
          openNewOrg={sp.new === "1"}
          users={users.map((u) => ({ id: u.id, name: u.name, email: u.email, role: u.role ?? "user", banned: !!u.banned, createdAt: u.createdAt.toISOString() }))}
          orgs={orgs.map((o) => ({ ...o, createdAt: o.createdAt.toISOString() }))}
        />
      </PageBody>
    </>
  );
}
