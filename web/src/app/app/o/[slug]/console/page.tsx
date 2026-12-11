import { notFound } from "next/navigation";
import { PageHeader } from "@/components/app/page-header";
import { orgContext } from "@/server/session";
import { listConnections, publicConnection } from "@/server/connections";
import { Console } from "@/components/console/console";
import { Empty } from "@/components/app/kit";

export const metadata = { title: "Console" };

export default async function ConsolePage(props: PageProps<"/app/o/[slug]/console">) {
  const { slug } = await props.params;
  const sp = await props.searchParams;
  const ctx = await orgContext(slug);
  if (!ctx.can("connection", "use")) notFound();
  const { envs, conns } = await listConnections(ctx.org.id);
  const list = conns.map((c) => ({ ...publicConnection(c, false), env: envs.find((e) => e.id === c.environmentId)?.name ?? "" }));
  return (
    <div className="flex h-svh flex-col">
      <PageHeader title="Console" description="psql-style terminal and SQL editor. Passwords stay on the server." />
      {list.length === 0 ? (
        <div className="p-6">
          <Empty title="No connections yet">Add a database connection under Environments first.</Empty>
        </div>
      ) : (
        <Console
          slug={slug}
          connections={list}
          initial={typeof sp.c === "string" ? sp.c : undefined}
          can={{ write: ctx.can("query", "write"), wal: ctx.can("oredb", "wal"), mirror: ctx.can("oredb", "mirror"), explain: ctx.can("logs", "read") }}
        />
      )}
    </div>
  );
}
