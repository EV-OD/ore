import { useEffect } from "react";
import { Settings2 } from "lucide-react";
import { PageHeader } from "@/components/app/page-header";
import { Loading } from "@/components/app/kit";
import { Button } from "@/components/ui/button";
import { LogSearch, type SavedQuery } from "@/components/logs/search";
import { useData } from "@/lib/data";
import { Link } from "@/lib/next";
import { useOrg } from "@/lib/session";

type Saved = { id: string; name: string; query: Partial<SavedQuery> | null; createdAt: number };

export default function LogsPage() {
  const { org, can } = useOrg();
  const slug = org.slug;
  const allowed = can("logs", "read");
  const { data: saved, error } = useData<Saved[]>(allowed ? `/o/${slug}/logs/searches` : null);
  useEffect(() => {
    document.title = "Logs";
  }, []);
  return (
    <div className="flex min-h-svh flex-col">
      <PageHeader
        title="Logs"
        description="Search this organization's events. Every search shows how much data it could skip."
        actions={
          (can("logs", "ingest") || can("logs", "manage")) && (
            <Button variant="outline" size="sm" render={<Link href={`/app/o/${slug}/logs/settings`} />}>
              <Settings2 /> Ingest and retention
            </Button>
          )
        }
      />
      {!allowed ? (
        <p className="p-6 text-sm text-muted-foreground">You don't have access to logs.</p>
      ) : !saved && error ? (
        <Loading error={error} />
      ) : (
        // render the search at once so ?q= runs without waiting for the saved list
        <LogSearch slug={slug} saved={(saved ?? []).map((s) => ({ id: s.id, name: s.name, query: { q: String(s.query?.q ?? ""), since: String(s.query?.since ?? "1h") } }))} />
      )}
    </div>
  );
}
