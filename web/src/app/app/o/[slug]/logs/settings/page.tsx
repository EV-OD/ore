import { notFound } from "next/navigation";
import { desc, eq } from "drizzle-orm";
import { headers } from "next/headers";
import { db } from "@/lib/db";
import { ingestKey, logSettings } from "@/lib/db/schema";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { orgContext } from "@/server/session";
import { storeStats } from "@/server/logs";
import { LogSettings } from "./settings";

export const metadata = { title: "Ingest and retention" };

export default async function LogSettingsPage(props: PageProps<"/app/o/[slug]/logs/settings">) {
  const { slug } = await props.params;
  const ctx = await orgContext(slug);
  if (!ctx.can("logs", "ingest") && !ctx.can("logs", "manage")) notFound();
  const [keys, [settings], stats] = await Promise.all([
    db.select().from(ingestKey).where(eq(ingestKey.organizationId, ctx.org.id)).orderBy(desc(ingestKey.createdAt)),
    db.select().from(logSettings).where(eq(logSettings.organizationId, ctx.org.id)),
    storeStats(ctx.org.id).catch(() => null),
  ]);
  const h = await headers();
  const origin = `${h.get("x-forwarded-proto") ?? "http"}://${h.get("host")}`;
  return (
    <>
      <PageHeader title="Ingest and retention" description="Send events with an ingest key; old data is dropped by part." />
      <PageBody>
        <LogSettings
          slug={slug}
          origin={origin}
          keys={keys.map((k) => ({ id: k.id, name: k.name, prefix: k.prefix, createdAt: k.createdAt.toISOString(), lastUsedAt: k.lastUsedAt?.toISOString() ?? null }))}
          retentionDays={settings?.retentionDays ?? null}
          stats={stats}
          can={{ ingest: ctx.can("logs", "ingest"), manage: ctx.can("logs", "manage") }}
        />
      </PageBody>
    </>
  );
}
