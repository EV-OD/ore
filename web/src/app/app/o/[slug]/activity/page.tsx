import { notFound } from "next/navigation";
import Link from "next/link";
import { and, desc, eq, lt } from "drizzle-orm";
import { db } from "@/lib/db";
import { activity, connection, user } from "@/lib/db/schema";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { orgContext } from "@/server/session";
import { Button } from "@/components/ui/button";

export const metadata = { title: "Activity" };
const KINDS = ["sql", "oredb", "logs", "ore", "admin"];

export default async function ActivityPage(props: PageProps<"/app/o/[slug]/activity">) {
  const { slug } = await props.params;
  const sp = await props.searchParams;
  const ctx = await orgContext(slug);
  if (!ctx.can("member", "update") && !ctx.can("organization", "update")) notFound();
  const kind = typeof sp.kind === "string" && KINDS.includes(sp.kind) ? sp.kind : null;
  const before = typeof sp.before === "string" ? new Date(sp.before) : null;
  const rows = await db
    .select({ a: activity, name: user.name, conn: connection.name })
    .from(activity)
    .leftJoin(user, eq(user.id, activity.userId))
    .leftJoin(connection, eq(connection.id, activity.connectionId))
    .where(and(eq(activity.organizationId, ctx.org.id), kind ? eq(activity.kind, kind) : undefined, before && !isNaN(+before) ? lt(activity.createdAt, before) : undefined))
    .orderBy(desc(activity.createdAt))
    .limit(100);
  const q = (k: string | null) => `?${k ? `kind=${k}` : ""}`;
  return (
    <>
      <PageHeader title="Activity" description="Every query, oredb session, log search, Ore run and membership change." />
      <PageBody>
        <nav className="mb-4 flex flex-wrap gap-1" aria-label="Filter by kind">
          {[null, ...KINDS].map((k) => (
            <Button key={k ?? "all"} size="sm" variant={kind === k ? "secondary" : "ghost"} render={<Link href={q(k)} />}>
              {k ?? "all"}
            </Button>
          ))}
        </nav>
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
              {rows.map(({ a, name, conn }) => (
                <tr key={a.id} className="align-top">
                  <td className="px-4 py-2 whitespace-nowrap text-muted-foreground tabular-nums">{a.createdAt.toLocaleString("en", { dateStyle: "short", timeStyle: "medium" })}</td>
                  <td className="px-4 py-2 whitespace-nowrap">{name ?? "—"}</td>
                  <td className="px-4 py-2">
                    <span className={a.ok ? "" : "text-destructive"}>{a.kind}</span>
                    {conn && <span className="block text-xs text-muted-foreground">{conn}</span>}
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
            <Button variant="outline" render={<Link href={`${q(kind)}&before=${rows[rows.length - 1].a.createdAt.toISOString()}`} />}>Older</Button>
          </div>
        )}
      </PageBody>
    </>
  );
}
