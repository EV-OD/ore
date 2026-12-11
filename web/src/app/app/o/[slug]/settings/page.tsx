import { notFound } from "next/navigation";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { orgContext } from "@/server/session";
import { OrgSettings } from "./settings";

export const metadata = { title: "Settings" };

export default async function SettingsPage(props: PageProps<"/app/o/[slug]/settings">) {
  const { slug } = await props.params;
  const ctx = await orgContext(slug);
  if (!ctx.can("organization", "update")) notFound();
  return (
    <>
      <PageHeader title="Settings" />
      <PageBody>
        <OrgSettings slug={slug} name={ctx.org.name} id={ctx.org.id} superadmin={ctx.superadmin} />
      </PageBody>
    </>
  );
}
