import { PageBody, PageHeader } from "@/components/app/page-header";
import { membersOf } from "@/server/actions/org";
import { roles } from "@/lib/permissions";
import { Members } from "./members";

export const metadata = { title: "Members" };

export default async function MembersPage(props: PageProps<"/app/o/[slug]/members">) {
  const { slug } = await props.params;
  const { ctx, members, customRoles } = await membersOf(slug);
  return (
    <>
      <PageHeader title="Members" description={`${members.length} people in ${ctx.org.name}`} />
      <PageBody>
        <Members
          slug={slug}
          me={ctx.session.user.id}
          members={members.map((m) => ({ ...m, createdAt: m.createdAt.toISOString() }))}
          roleNames={[...Object.keys(roles), ...customRoles.map((r) => r.role)]}
          can={{ add: ctx.can("member", "create"), update: ctx.can("member", "update"), remove: ctx.can("member", "delete") }}
        />
      </PageBody>
    </>
  );
}
