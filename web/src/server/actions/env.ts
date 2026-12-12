"use server";
import { z } from "zod";
import { and, eq } from "drizzle-orm";
import { revalidatePath } from "next/cache";
import { db } from "@/lib/db";
import { connection, environment } from "@/lib/db/schema";
import { requirePerm } from "../session";
import { seal } from "../crypto";
import { getConnection, pgClient } from "../connections";
import { attempt } from "./util";
import { syncCaptures } from "../capture";

const Env = z.object({ name: z.string().trim().min(1).max(60), description: z.string().trim().max(300).optional() });

export async function createEnvironment(slug: string, input: z.input<typeof Env>) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "environment", "create");
    const v = Env.parse(input);
    const [e] = await db.insert(environment).values({ organizationId: ctx.org.id, name: v.name, description: v.description || null, createdBy: ctx.session.user.id }).returning();
    revalidatePath(`/app/o/${slug}/environments`);
    return { id: e.id };
  });
}

export async function deleteEnvironment(slug: string, id: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "environment", "delete");
    await db.delete(environment).where(and(eq(environment.id, id), eq(environment.organizationId, ctx.org.id)));
    revalidatePath(`/app/o/${slug}/environments`);
    return {};
  });
}

const Conn = z.object({
  environmentId: z.string().min(1),
  name: z.string().trim().min(1).max(60),
  host: z.string().trim().min(1).max(255).regex(/^[A-Za-z0-9.\-:_\[\]]+$/, "Host may contain letters, digits, dots, dashes and colons"),
  port: z.coerce.number().int().min(1).max(65535),
  database: z.string().trim().min(1).max(63).regex(/^[^\s'"\\]+$/, "No spaces or quotes"),
  username: z.string().trim().min(1).max(63).regex(/^[^\s'"\\]+$/, "No spaces or quotes"),
  password: z.string().max(500).optional(),
  sslmode: z.enum(["disable", "prefer", "require", "verify-full"]),
  replication: z.boolean(),
  readOnly: z.boolean(),
});
export type ConnInput = z.input<typeof Conn>;

export async function saveConnection(slug: string, input: ConnInput, id?: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "connection", id ? "update" : "create");
    const v = Conn.parse(input);
    const [env] = await db.select().from(environment).where(and(eq(environment.id, v.environmentId), eq(environment.organizationId, ctx.org.id)));
    if (!env) throw new Error("Environment not found.");
    const values = {
      environmentId: v.environmentId,
      name: v.name,
      host: v.host,
      port: v.port,
      database: v.database,
      username: v.username,
      sslmode: v.sslmode,
      replication: v.replication,
      readOnly: v.readOnly,
      // an empty password field on edit keeps the stored one
      ...(v.password ? { passwordEnc: seal(v.password) } : {}),
    };
    if (id) {
      await db.update(connection).set(values).where(and(eq(connection.id, id), eq(connection.organizationId, ctx.org.id)));
    } else {
      await db.insert(connection).values({ ...values, organizationId: ctx.org.id, createdBy: ctx.session.user.id });
    }
    // a new password, host or table list restarts its capture
    if (id) await syncCaptures().catch(() => {});
    revalidatePath(`/app/o/${slug}`, "layout");
    return {};
  });
}

export async function deleteConnection(slug: string, id: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "connection", "delete");
    await db.delete(connection).where(and(eq(connection.id, id), eq(connection.organizationId, ctx.org.id)));
    await syncCaptures().catch(() => {});
    revalidatePath(`/app/o/${slug}`, "layout");
    return {};
  });
}

/** Try to connect: with the saved connection (id) or with the form's values before saving. */
export async function testConnection(slug: string, input: ConnInput | null, id?: string) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "connection", id && !input ? "use" : "create");
    let row;
    let pw: string | undefined;
    if (input) {
      const v = Conn.parse(input);
      const saved = id ? await getConnection(ctx.org.id, id) : null;
      row = { ...v, id: id ?? "new", organizationId: ctx.org.id, passwordEnc: saved?.passwordEnc ?? null, captureTables: null, captureSnapshot: false, createdBy: null, createdAt: new Date() };
      pw = v.password || undefined;
      if (!pw && saved?.passwordEnc) pw = undefined;
    } else row = await getConnection(ctx.org.id, id!);
    const c = pw !== undefined ? pgClient(row, pw) : pgClient(row);
    const t0 = Date.now();
    await c.connect();
    try {
      const r = await c.query("select version() as v, current_setting('server_version_num') as n, pg_is_in_recovery() as standby, current_setting('wal_level') as wal");
      const x = r.rows[0];
      return { version: String(x.v).split(" on ")[0], standby: !!x.standby, walLevel: String(x.wal), ms: Date.now() - t0 };
    } finally {
      await c.end();
    }
  });
}

const Capture = z.object({
  tables: z
    .array(z.string().trim().regex(/^[A-Za-z_][A-Za-z0-9_$]*\.[A-Za-z_][A-Za-z0-9_$]*$/, "Tables look like schema.table, for example public.orders"))
    .max(50),
  snapshot: z.boolean(),
});

/**
 * Turn change capture on (with tables) or off (no tables) for a connection.
 * Checks the tables exist and the user may stream WAL before saving.
 */
export async function setCapture(slug: string, id: string, input: z.input<typeof Capture>) {
  return attempt(async () => {
    const ctx = await requirePerm(slug, "connection", "update");
    const v = Capture.parse(input);
    const tables = [...new Set(v.tables)];
    const conn = await getConnection(ctx.org.id, id);
    if (tables.length) {
      if (!conn.replication) throw new Error("Turn on Replication for this connection first: capture streams WAL from it.");
      const c = pgClient(conn);
      await c.connect();
      try {
        const r = await c.query("select rolreplication or rolsuper as ok from pg_roles where rolname = current_user");
        if (!r.rows[0]?.ok) throw new Error(`${conn.username} needs the REPLICATION attribute (ALTER ROLE ${conn.username} REPLICATION).`);
        for (const t of tables) {
          const x = await c.query("select to_regclass($1) is not null as found, has_table_privilege(to_regclass($1), 'select') as can", [t]).catch(() => null);
          if (!x?.rows[0]?.found) throw new Error(`Table ${t} doesn't exist in ${conn.database}.`);
          if (!x.rows[0].can) throw new Error(`${conn.username} can't read ${t} (GRANT SELECT ON ${t} TO ${conn.username}).`);
        }
      } finally {
        await c.end();
      }
    }
    await db
      .update(connection)
      .set({ captureTables: tables.length ? tables.join(",") : null, captureSnapshot: v.snapshot })
      .where(and(eq(connection.id, id), eq(connection.organizationId, ctx.org.id)));
    await syncCaptures();
    revalidatePath(`/app/o/${slug}/environments`);
    return {};
  });
}
