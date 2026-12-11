import Link from "next/link";
import { notFound } from "next/navigation";
import { desc, eq } from "drizzle-orm";
import { Settings2 } from "lucide-react";
import { db } from "@/lib/db";
import { savedSearch } from "@/lib/db/schema";
import { PageHeader } from "@/components/app/page-header";
import { Button } from "@/components/ui/button";
import { orgContext } from "@/server/session";
import { LogSearch } from "./search";

export const metadata = { title: "Logs" };

export default async function LogsPage(props: PageProps<"/app/o/[slug]/logs">) {
  const { slug } = await props.params;
  const ctx = await orgContext(slug);
  if (!ctx.can("logs", "read")) notFound();
  const saved = await db.select().from(savedSearch).where(eq(savedSearch.organizationId, ctx.org.id)).orderBy(desc(savedSearch.createdAt));
  return (
    <div className="flex min-h-svh flex-col">
      <PageHeader
        title="Logs"
        description="Search this organization's events. Every search shows how much data it could skip."
        actions={
          (ctx.can("logs", "ingest") || ctx.can("logs", "manage")) && (
            <Button variant="outline" size="sm" render={<Link href={`/app/o/${slug}/logs/settings`} />}>
              <Settings2 /> Ingest and retention
            </Button>
          )
        }
      />
      <LogSearch slug={slug} saved={saved.map((s) => ({ id: s.id, name: s.name, query: s.query as SavedQuery }))} />
    </div>
  );
}

export type SavedQuery = { q: string; since: string };
