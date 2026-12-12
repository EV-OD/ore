import { useEffect } from "react";
import { Loading } from "@/components/app/kit";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { Button } from "@/components/ui/button";
import { useData } from "@/lib/data";
import { Link, useSearchParams } from "@/lib/next";
import { useOrg } from "@/lib/session";

const KINDS = ["sql", "oredb", "logs", "ore", "admin"];

type Item = {
  id: string;
  kind: string;
  text: string;
  ok: boolean;
  rows: number | null;
  ms: number | null;
  error: string | null;
  createdAt: number;
  userName: string | null;
  connectionName: string | null;
};

export default function ActivityPage() {
  const ctx = useOrg();
  const slug = ctx.org.slug;
  const sp = useSearchParams();
  const allowed = ctx.can("member", "update") || ctx.can("organization", "update");
  const k0 = sp.get("kind");
  const kind = k0 && KINDS.includes(k0) ? k0 : null;
  const b0 = Number(sp.get("before"));
  const before = b0 > 0 ? b0 : null;
  const params = new URLSearchParams();
  if (kind) params.set("kind", kind);
  if (before) params.set("before", String(before));
  const { data, error } = useData<{ items: Item[] }>(allowed ? `/o/${slug}/activity?${params}` : null);
  useEffect(() => {
    document.title = "Activity · Ore Hub";
  }, []);
  const base = `/app/o/${slug}/activity`;
  const q = (k: string | null) => `${base}?${k ? `kind=${k}` : ""}`;
  const rows = data?.items ?? [];
  return (
    <>
      <PageHeader title="Activity" description="Every query, oredb session, log search, Ore run and membership change." />
      {!allowed ? (
        <PageBody>
          <p className="text-sm text-muted-foreground">You don&apos;t have access to the activity log. Only admins see it.</p>
        </PageBody>
      ) : (
        <PageBody>
          <nav className="mb-4 flex flex-wrap gap-1" aria-label="Filter by kind">
            {[null, ...KINDS].map((k) => (
              <Button key={k ?? "all"} size="sm" variant={kind === k ? "secondary" : "ghost"} render={<Link href={q(k)} />}>
                {k ?? "all"}
              </Button>
            ))}
          </nav>
          {!data ? (
            <Loading error={error} />
          ) : (
            <>
              <div className="overflow-x-auto rounded-lg border bg-card">
                <table className="w-full text-sm">
                  <thead className="border-b text-left text-xs text-muted-foreground">
                    <tr>
                      <th className="px-4 py-2 font-medium">When</th>
                      <th className="px-4 py-2 font-medium">Who</th>
                      <th className="px-4 py-2 font-medium">Kind</th>
                      <th className="px-4 py-2 font-medium">What</th>
                      <th className="px-4 py-2 text-right font-medium">Rows</th>
                      <th className="px-4 py-2 text-right font-medium">Time</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y">
                    {rows.map((a) => (
                      <tr key={a.id} className="align-top">
                        <td className="px-4 py-2 whitespace-nowrap text-muted-foreground tabular-nums">{new Date(a.createdAt).toLocaleString("en", { dateStyle: "short", timeStyle: "medium" })}</td>
                        <td className="px-4 py-2 whitespace-nowrap">{a.userName ?? "—"}</td>
                        <td className="px-4 py-2">
                          <span className={a.ok ? "" : "text-destructive"}>{a.kind}</span>
                          {a.connectionName && <span className="block text-xs text-muted-foreground">{a.connectionName}</span>}
                        </td>
                        <td className="max-w-xl px-4 py-2">
                          <code className="line-clamp-3 font-mono text-xs break-all">{a.text}</code>
                          {a.error && <p className="mt-1 text-xs text-destructive">{a.error}</p>}
                        </td>
                        <td className="px-4 py-2 text-right tabular-nums">{a.rows ?? ""}</td>
                        <td className="px-4 py-2 text-right whitespace-nowrap tabular-nums text-muted-foreground">{a.ms != null ? `${a.ms} ms` : ""}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
                {rows.length === 0 && <p className="p-6 text-center text-sm text-muted-foreground">Nothing recorded{kind ? ` for ${kind}` : ""} yet.</p>}
              </div>
              {rows.length === 100 && (
                <div className="mt-4 flex justify-center">
                  <Button variant="outline" render={<Link href={`${q(kind)}&before=${rows[rows.length - 1].createdAt}`} />}>Older</Button>
                </div>
              )}
            </>
          )}
        </PageBody>
      )}
    </>
  );
}
