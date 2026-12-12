import { useEffect } from "react";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { Loading } from "@/components/app/kit";
import { LogSettings, type Key, type Stats } from "@/components/logs/settings";
import { useData } from "@/lib/data";
import { useOrg } from "@/lib/session";

type Settings = { keys: Key[]; retentionDays: number | null; canIngest: boolean; canManage: boolean };

export default function LogSettingsPage() {
  const { org, can } = useOrg();
  const slug = org.slug;
  const allowed = can("logs", "ingest") || can("logs", "manage");
  const { data, error } = useData<Settings>(allowed ? `/o/${slug}/logs/settings` : null);
  // store stats are optional: the aside is hidden when they can't be read
  const { data: stats } = useData<NonNullable<Stats>>(allowed ? `/o/${slug}/logs?stats=1` : null);
  useEffect(() => {
    document.title = "Ingest and retention";
  }, []);
  return (
    <>
      <PageHeader title="Ingest and retention" description="Send events with an ingest key; old data is dropped by part." />
      <PageBody>
        {!allowed ? (
          <p className="text-sm text-muted-foreground">You don't have access to log ingest or retention.</p>
        ) : !data ? (
          <Loading error={error} />
        ) : (
          <LogSettings
            slug={slug}
            origin={location.origin}
            keys={[...data.keys].sort((a, b) => b.createdAt - a.createdAt)}
            retentionDays={data.retentionDays}
            stats={stats ?? null}
            can={{ ingest: data.canIngest, manage: data.canManage }}
          />
        )}
      </PageBody>
    </>
  );
}
