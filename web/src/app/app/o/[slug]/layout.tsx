import { Shell } from "@/components/app/shell";
import { orgContext } from "@/server/session";

export default async function OrgLayout({ children, params }: LayoutProps<"/app/o/[slug]">) {
  const { slug } = await params;
  const ctx = await orgContext(slug);
  return <Shell current={{ slug, name: ctx.org.name, perms: ctx.perms, role: ctx.role }}>{children}</Shell>;
}
