import { pgTable, text, integer, timestamp, boolean, jsonb, index, uniqueIndex } from "drizzle-orm/pg-core";
import { organization, user } from "./auth-schema";

export * from "./auth-schema";

const id = () => text("id").primaryKey().$defaultFn(() => crypto.randomUUID());
const created = () => timestamp("created_at").defaultNow().notNull();

/** A group of connections: production, staging, a customer's site. */
export const environment = pgTable(
  "environment",
  {
    id: id(),
    organizationId: text("organization_id").notNull().references(() => organization.id, { onDelete: "cascade" }),
    name: text("name").notNull(),
    description: text("description"),
    createdBy: text("created_by").references(() => user.id, { onDelete: "set null" }),
    createdAt: created(),
  },
  (t) => [uniqueIndex("environment_org_name").on(t.organizationId, t.name)],
);

/** A PostgreSQL server. The password is stored encrypted (AES-256-GCM) and never sent to the browser. */
export const connection = pgTable(
  "connection",
  {
    id: id(),
    organizationId: text("organization_id").notNull().references(() => organization.id, { onDelete: "cascade" }),
    environmentId: text("environment_id").notNull().references(() => environment.id, { onDelete: "cascade" }),
    name: text("name").notNull(),
    host: text("host").notNull(),
    port: integer("port").notNull().default(5432),
    database: text("database").notNull(),
    username: text("username").notNull(),
    passwordEnc: text("password_enc"),
    sslmode: text("sslmode").notNull().default("prefer"),
    /** a standby (or primary) that accepts replication connections, for oredb */
    replication: boolean("replication").notNull().default(false),
    readOnly: boolean("read_only").notNull().default(true),
    /** change capture into the org's log store: schema.table names, comma-separated; null = off */
    captureTables: text("capture_tables"),
    /** store every row as op=snapshot each time capture starts */
    captureSnapshot: boolean("capture_snapshot").notNull().default(false),
    createdBy: text("created_by").references(() => user.id, { onDelete: "set null" }),
    createdAt: created(),
  },
  (t) => [index("connection_env").on(t.environmentId)],
);

/** Every console command, for the audit page. */
export const activity = pgTable(
  "activity",
  {
    id: id(),
    organizationId: text("organization_id").notNull().references(() => organization.id, { onDelete: "cascade" }),
    userId: text("user_id").references(() => user.id, { onDelete: "set null" }),
    kind: text("kind").notNull(), // sql | oredb | ore | logs | admin
    connectionId: text("connection_id").references(() => connection.id, { onDelete: "set null" }),
    text: text("text").notNull(),
    ok: boolean("ok").notNull(),
    rows: integer("rows"),
    ms: integer("ms"),
    error: text("error"),
    createdAt: created(),
  },
  (t) => [index("activity_org_time").on(t.organizationId, t.createdAt)],
);

/** Bearer keys for POST /api/ingest. Only a SHA-256 of the key is kept. */
export const ingestKey = pgTable("ingest_key", {
  id: id(),
  organizationId: text("organization_id").notNull().references(() => organization.id, { onDelete: "cascade" }),
  name: text("name").notNull(),
  prefix: text("prefix").notNull(),
  hash: text("hash").notNull().unique(),
  createdBy: text("created_by").references(() => user.id, { onDelete: "set null" }),
  lastUsedAt: timestamp("last_used_at"),
  createdAt: created(),
});

export const savedSearch = pgTable("saved_search", {
  id: id(),
  organizationId: text("organization_id").notNull().references(() => organization.id, { onDelete: "cascade" }),
  name: text("name").notNull(),
  query: jsonb("query").notNull(),
  createdBy: text("created_by").references(() => user.id, { onDelete: "set null" }),
  createdAt: created(),
});

export const logSettings = pgTable("log_settings", {
  organizationId: text("organization_id").primaryKey().references(() => organization.id, { onDelete: "cascade" }),
  retentionDays: integer("retention_days"),
});

/** Ore source files in an organization's workspace. */
export const oreFile = pgTable(
  "ore_file",
  {
    id: id(),
    organizationId: text("organization_id").notNull().references(() => organization.id, { onDelete: "cascade" }),
    path: text("path").notNull(),
    content: text("content").notNull().default(""),
    updatedBy: text("updated_by").references(() => user.id, { onDelete: "set null" }),
    updatedAt: timestamp("updated_at").defaultNow().notNull(),
  },
  (t) => [uniqueIndex("ore_file_org_path").on(t.organizationId, t.path)],
);
