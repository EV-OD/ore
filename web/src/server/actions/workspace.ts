"use server";
import { z } from "zod";
import { and, eq } from "drizzle-orm";
import { revalidatePath } from "next/cache";
import { db } from "@/lib/db";
import { ingestKey, logSettings, oreFile, savedSearch } from "@/lib/db/schema";
import { orgContext, requirePerm } from "../session";
import { sha256, token } from "../crypto";
import { retain } from "../logs";
import { attempt } from "./util";

const FilePath = z.string().trim().regex(/^[A-Za-z0-9_\-./]+\.(ore|oml)$/, "Name files like main.ore or lib/util.ore").refine((p) => !p.split("/").includes(".."));

export async function listFiles(slug: string) {
  const ctx = await orgContext(slug);
  return db.select().from(oreFile).where(eq(oreFile.organizationId, ctx.org.id)).orderBy(oreFile.path);
}

export async function saveFile(slug: string, path: string, content: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "ore", "run");
    const p = FilePath.parse(path);
    if (content.length > 500_000) throw new Error("Files are limited to 500 KB.");
    await db
      .insert(oreFile)
      .values({ organizationId: ctx.org.id, path: p, content, updatedBy: ctx.session.user.id })
      .onConflictDoUpdate({ target: [oreFile.organizationId, oreFile.path], set: { content, updatedBy: ctx.session.user.id, updatedAt: new Date() } });
    return {};
  });
}

export async function renameFile(slug: string, from: string, to: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "ore", "run");
    await db.update(oreFile).set({ path: FilePath.parse(to), updatedAt: new Date() }).where(and(eq(oreFile.organizationId, ctx.org.id), eq(oreFile.path, from)));
    return {};
  });
}

export async function deleteFile(slug: string, path: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "ore", "run");
    await db.delete(oreFile).where(and(eq(oreFile.organizationId, ctx.org.id), eq(oreFile.path, path)));
    return {};
  });
}

export async function createIngestKey(slug: string, name: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "logs", "ingest");
    const n = z.string().trim().min(1).max(60).parse(name);
    const key = `ohk_${token(24)}`;
    await db.insert(ingestKey).values({ organizationId: ctx.org.id, name: n, prefix: key.slice(0, 10), hash: sha256(key), createdBy: ctx.session.user.id });
    revalidatePath(`/app/o/${slug}/logs/settings`);
    return { key };
  });
}

export async function deleteIngestKey(slug: string, id: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "logs", "ingest");
    await db.delete(ingestKey).where(and(eq(ingestKey.id, id), eq(ingestKey.organizationId, ctx.org.id)));
    revalidatePath(`/app/o/${slug}/logs/settings`);
    return {};
  });
}

export async function saveSearch(slug: string, name: string, query: Record<string, unknown>) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "logs", "read");
    const n = z.string().trim().min(1).max(80).parse(name);
    await db.insert(savedSearch).values({ organizationId: ctx.org.id, name: n, query, createdBy: ctx.session.user.id });
    revalidatePath(`/app/o/${slug}/logs`);
    return {};
  });
}

export async function deleteSearch(slug: string, id: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "logs", "read");
    await db.delete(savedSearch).where(and(eq(savedSearch.id, id), eq(savedSearch.organizationId, ctx.org.id)));
    revalidatePath(`/app/o/${slug}/logs`);
    return {};
  });
}

export async function setRetention(slug: string, days: number | null) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "logs", "manage");
    const d = days === null ? null : z.number().int().min(1).max(3650).parse(days);
    await db.insert(logSettings).values({ organizationId: ctx.org.id, retentionDays: d }).onConflictDoUpdate({ target: logSettings.organizationId, set: { retentionDays: d } });
    const dropped = d ? (await retain(ctx.org.id, d)).parts_dropped : 0;
    revalidatePath(`/app/o/${slug}/logs/settings`);
    return { dropped };
  });
}
