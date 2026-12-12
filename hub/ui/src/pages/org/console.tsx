import { useEffect } from "react";
import { PageHeader } from "@/components/app/page-header";
import { Empty, Loading } from "@/components/app/kit";
import { Console } from "@/components/console/console";
import { useData } from "@/lib/data";
import { useSearchParams } from "@/lib/next";
import { useOrg } from "@/lib/session";
import type { PublicConnection } from "@/lib/types";

type Connections = { environments: { id: string; name: string }[]; connections: PublicConnection[] };

export default function ConsolePage() {
  const { org, can } = useOrg();
  const sp = useSearchParams();
  const allowed = can("connection", "use");
  const { data, error } = useData<Connections>(allowed ? `/o/${org.slug}/connections` : null);
  useEffect(() => {
    document.title = "Console";
  }, []);

  const header = <PageHeader title="Console" description="psql-style terminal and SQL editor. Passwords stay on the server." />;
  if (!allowed) {
    return (
      <div className="flex h-svh flex-col">
        {header}
        <p className="p-6 text-sm text-muted-foreground">You don't have access to the console.</p>
      </div>
    );
  }
  if (!data) {
    return (
      <div className="flex h-svh flex-col">
        {header}
        <Loading error={error} />
      </div>
    );
  }
  const list = data.connections.map((c) => ({ ...c, env: data.environments.find((e) => e.id === c.environmentId)?.name ?? "" }));
  const initial = sp.get("c") ?? undefined;
  return (
    <div className="flex h-svh flex-col">
      {header}
      {list.length === 0 ? (
        <div className="p-6">
          <Empty title="No connections yet">Add a database connection under Environments first.</Empty>
        </div>
      ) : (
        <Console
          slug={org.slug}
          connections={list}
          initial={initial}
          can={{ write: can("query", "write"), wal: can("oredb", "wal"), mirror: can("oredb", "mirror"), explain: can("logs", "read") }}
        />
      )}
    </div>
  );
}
