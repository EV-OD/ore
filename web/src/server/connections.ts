import "server-only";
import { Client } from "pg";
import { and, eq } from "drizzle-orm";
import { db } from "@/lib/db";
import { connection, environment } from "@/lib/db/schema";
import { open } from "./crypto";

export type ConnRow = typeof connection.$inferSelect;

export async function getConnection(orgId: string, id: string) {
  const [c] = await db.select().from(connection).where(and(eq(connection.id, id), eq(connection.organizationId, orgId)));
  if (!c) throw new Error("connection not found");
  return c;
}

export function password(c: ConnRow) {
  return c.passwordEnc ? open(c.passwordEnc) : undefined;
}

export function pgClient(c: ConnRow, pw = password(c)) {
  return new Client({
    host: c.host,
    port: c.port,
    database: c.database,
    user: c.username,
    password: pw,
    ssl: c.sslmode === "disable" || c.sslmode === "prefer" ? undefined : { rejectUnauthorized: c.sslmode === "verify-full" },
    connectionTimeoutMillis: 8000,
    statement_timeout: 30_000,
    application_name: "ore-hub",
  });
}

/** connection string for oredb; the password goes in PGPASSWORD, never on the command line */
export function oredbConn(c: ConnRow) {
  return `host=${c.host} port=${c.port} user=${c.username} dbname=${c.database}`;
}

/** what the browser may see: no password, and host details only for people who can edit */
export function publicConnection(c: ConnRow, canEdit: boolean) {
  return {
    id: c.id,
    environmentId: c.environmentId,
    name: c.name,
    database: c.database,
    replication: c.replication,
    readOnly: c.readOnly,
    hasPassword: !!c.passwordEnc,
    captureTables: c.captureTables ? c.captureTables.split(",") : [],
    captureSnapshot: c.captureSnapshot,
    ...(canEdit ? { host: c.host, port: c.port, username: c.username, sslmode: c.sslmode } : {}),
  };
}
export type PublicConnection = ReturnType<typeof publicConnection>;

export async function listConnections(orgId: string) {
  const envs = await db.select().from(environment).where(eq(environment.organizationId, orgId)).orderBy(environment.name);
  const conns = await db.select().from(connection).where(eq(connection.organizationId, orgId)).orderBy(connection.name);
  return { envs, conns };
}
