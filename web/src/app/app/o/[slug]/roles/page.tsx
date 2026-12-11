import { notFound } from "next/navigation";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { membersOf } from "@/server/actions/org";
import { roles, statement } from "@/lib/permissions";
import { Roles } from "./roles";

export const metadata = { title: "Roles" };

export default async function RolesPage(props: PageProps<"/app/o/[slug]/roles">) {
  const { slug } = await props.params;
  const { ctx, members, customRoles } = await membersOf(slug);
  if (!ctx.can("ac", "read") && !ctx.can("ac", "create")) notFound();
  const usage = (r: string) => members.filter((m) => m.role.split(",").includes(r)).length;
  return (
    <>
      <PageHeader title="Roles" description="What each role may do. Give members several roles to combine them." />
      <PageBody>
        <Roles
          slug={slug}
          statement={statement as unknown as Record<string, string[]>}
          builtin={Object.entries(roles).map(([name, r]) => ({ name, permission: r.statements as unknown as Record<string, string[]>, members: usage(name) }))}
          custom={customRoles.map((r) => ({ id: r.id, name: r.role, permission: JSON.parse(r.permission), members: usage(r.role) }))}
          can={{ create: ctx.can("ac", "create"), update: ctx.can("ac", "update"), delete: ctx.can("ac", "delete") }}
        />
      </PageBody>
    </>
  );
}
