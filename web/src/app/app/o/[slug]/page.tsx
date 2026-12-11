import Link from "next/link";
import { count, desc, eq } from "drizzle-orm";
import { Code2, Database, ScrollText, SquareTerminal } from "lucide-react";
import { db } from "@/lib/db";
import { activity, connection, environment, member, user } from "@/lib/db/schema";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { orgContext } from "@/server/session";
import { storeStats } from "@/server/logs";
import { ago, bytes, nsTime, num } from "@/lib/format";

export default async function Overview(props: PageProps<"/app/o/[slug]">) {
  const { slug } = await props.params;
  const ctx = await orgContext(slug);
  const id = ctx.org.id;
  const [[envs], [conns], [members], recent, logs] = await Promise.all([
    db.select({ n: count() }).from(environment).where(eq(environment.organizationId, id)),
    db.select({ n: count() }).from(connection).where(eq(connection.organizationId, id)),
    db.select({ n: count() }).from(member).where(eq(member.organizationId, id)),
    db
      .select({ a: activity, name: user.name })
      .from(activity)
      .leftJoin(user, eq(user.id, activity.userId))
      .where(eq(activity.organizationId, id))
      .orderBy(desc(activity.createdAt))
      .limit(8),
    ctx.can("logs", "read") ? storeStats(id).catch(() => null) : Promise.resolve(null),
  ]);
  const tools = [
    { href: "console", icon: SquareTerminal, title: "Console", text: "Run SQL and oredb against a connection. You never see its password.", show: ctx.can("connection", "use") },
    { href: "logs", icon: ScrollText, title: "Logs", text: "Search events by time, labels, words and fields.", show: ctx.can("logs", "read") },
    { href: "ide", icon: Code2, title: "Ore IDE", text: "Write Ore, see the assembly, run it in a sandbox.", show: ctx.can("ore", "run") },
    { href: "environments", icon: Database, title: "Environments", text: "Group connections by where they run.", show: true },
  ].filter((t) => t.show);
  return (
    <>
      <PageHeader title={ctx.org.name} description={`Signed in as ${ctx.session.user.name} · ${ctx.role.split(",").join(", ")}`} />
      <PageBody className="space-y-10">
        <dl className="grid grid-cols-2 gap-x-8 gap-y-6 border-b pb-8 sm:grid-cols-4">
          <Stat label="Environments" value={num(envs.n)} />
          <Stat label="Connections" value={num(conns.n)} />
          <Stat label="Members" value={num(members.n)} />
          <Stat
            label="Log events"
            value={logs ? num(logs.rows_in_parts + logs.memtable_rows) : "—"}
            note={logs?.max_time ? `${bytes(logs.part_bytes)} on disk, newest ${nsTime(logs.max_time)}` : undefined}
          />
        </dl>
        <section className="grid gap-px overflow-hidden rounded-lg border bg-border sm:grid-cols-2">
          {tools.map((t) => (
            <Link key={t.href} href={`/app/o/${slug}/${t.href}`} className="group flex gap-4 bg-card p-5 transition-colors hover:bg-accent/60 focus-visible:bg-accent/60 focus-visible:outline-none">
              <t.icon className="mt-0.5 size-5 shrink-0 text-primary" />
              <span>
                <span className="font-medium">{t.title}</span>
                <span className="mt-0.5 block text-sm text-muted-foreground">{t.text}</span>
              </span>
            </Link>
          ))}
        </section>
        <section>
          <h2 className="text-sm font-semibold">Recent activity</h2>
          {recent.length === 0 ? (
            <p className="mt-3 text-sm text-muted-foreground">Nothing yet. Queries, oredb sessions, log searches and Ore runs show up here.</p>
          ) : (
            <ul className="mt-3 divide-y rounded-lg border bg-card">
              {recent.map(({ a, name }) => (
                <li key={a.id} className="flex items-center gap-3 px-4 py-2.5 text-sm">
                  <span className={`size-1.5 shrink-0 rounded-full ${a.ok ? "bg-primary" : "bg-destructive"}`} aria-label={a.ok ? "succeeded" : "failed"} />
                  <span className="w-16 shrink-0 text-xs text-muted-foreground">{a.kind}</span>
                  <code className="min-w-0 flex-1 truncate font-mono text-xs">{a.text}</code>
                  <span className="hidden shrink-0 text-xs text-muted-foreground sm:block">{name ?? "deleted user"}</span>
                  <span className="w-20 shrink-0 text-right text-xs text-muted-foreground">{ago(a.createdAt)}</span>
                </li>
              ))}
            </ul>
          )}
        </section>
      </PageBody>
    </>
  );
}

function Stat({ label, value, note }: { label: string; value: string; note?: string }) {
  return (
    <div>
      <dt className="text-sm text-muted-foreground">{label}</dt>
      <dd className="mt-1 text-3xl font-semibold tabular-nums tracking-tight">{value}</dd>
      {note && <dd className="mt-1 text-xs text-muted-foreground">{note}</dd>}
    </div>
  );
}
