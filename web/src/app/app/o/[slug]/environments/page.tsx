import { PageBody, PageHeader } from "@/components/app/page-header";
import { orgContext } from "@/server/session";
import { listConnections, publicConnection } from "@/server/connections";
import { captureStatusById } from "@/server/capture";
import { Environments } from "./environments";

export const metadata = { title: "Environments" };

export default async function EnvironmentsPage(props: PageProps<"/app/o/[slug]/environments">) {
  const { slug } = await props.params;
  const ctx = await orgContext(slug);
  const { envs, conns } = await listConnections(ctx.org.id);
  const canEdit = ctx.can("connection", "update") || ctx.can("connection", "create");
  const capturing = conns.some((c) => c.captureTables);
  const status = capturing ? await captureStatusById() : {};
  return (
    <>
      <PageHeader title="Environments" description="Database connections, grouped by where they run. Passwords are encrypted and never shown." />
      <PageBody>
        <Environments
          slug={slug}
          envs={envs.map((e) => ({ id: e.id, name: e.name, description: e.description }))}
          conns={conns.map((c) => publicConnection(c, canEdit))}
          capture={status}
          canSearchLogs={ctx.can("logs", "read")}
          can={{
            envCreate: ctx.can("environment", "create"),
            envDelete: ctx.can("environment", "delete"),
            connCreate: ctx.can("connection", "create"),
            connUpdate: ctx.can("connection", "update"),
            connDelete: ctx.can("connection", "delete"),
            connUse: ctx.can("connection", "use"),
          }}
        />
      </PageBody>
    </>
  );
}
