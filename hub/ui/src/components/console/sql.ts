import { ApiError, api } from "@/lib/api";

export type SqlResult = { command: string; rowCount: number | null; fields: { name: string; type: number }[]; rows: unknown[][]; truncated: boolean };
export type SqlResponse = { results: SqlResult[]; ms: number; readOnly: boolean } | { error: string; position?: number; hint?: string };

/** POST /o/{slug}/sql; a 400 carries {error, position?, hint?}, which is returned as the response */
export async function runSql(slug: string, connectionId: string, sql: string): Promise<SqlResponse> {
  try {
    return await api<SqlResponse>("POST", `/o/${slug}/sql`, { connectionId, sql });
  } catch (e) {
    if (e instanceof ApiError) {
      const b = e.body ?? {};
      return {
        error: typeof b.error === "string" ? b.error : e.message,
        position: typeof b.position === "number" ? b.position : undefined,
        hint: typeof b.hint === "string" && b.hint ? b.hint : undefined,
      };
    }
    throw e;
  }
}

export const cell = (v: unknown) => (v === null ? "NULL" : typeof v === "object" ? JSON.stringify(v) : String(v));

/** psql's aligned output */
export function psqlTable(r: SqlResult): string {
  if (!r.fields.length) return `${r.command}${r.rowCount !== null && r.command !== "SET" ? ` ${r.rowCount}` : ""}`;
  const head = r.fields.map((f) => f.name);
  const body = r.rows.map((row) => row.map((v) => (v === null ? "" : cell(v)).replace(/\n/g, "↵")));
  const w = head.map((h, i) => Math.min(60, Math.max(h.length, ...body.map((b) => b[i].length))));
  const fit = (s: string, n: number) => (s.length > n ? s.slice(0, n - 1) + "…" : s);
  const line = (cols: string[], center = false) =>
    " " + cols.map((c, i) => {
      const s = fit(c, w[i]);
      if (center) {
        const pad = w[i] - s.length;
        return " ".repeat(Math.floor(pad / 2)) + s + " ".repeat(Math.ceil(pad / 2));
      }
      return s.padEnd(w[i]);
    }).join(" | ");
  const out = [line(head, true), w.map((n) => "-".repeat(n + 2)).join("+").slice(0), ...body.map((b) => line(b))];
  out.push(`(${r.rowCount ?? r.rows.length} row${(r.rowCount ?? r.rows.length) === 1 ? "" : "s"})${r.truncated ? `, showing the first ${r.rows.length}` : ""}`);
  return out.join("\n");
}

/** psql backslash commands, translated to catalog queries */
export function metaCommand(input: string): { sql?: string; text?: string } | null {
  const [cmd, ...rest] = input.trim().split(/\s+/);
  const arg = rest.join(" ").replace(/'/g, "''");
  switch (cmd) {
    case "\\dt":
      return {
        sql: `select n.nspname as schema, c.relname as name, case c.relkind when 'r' then 'table' when 'p' then 'partitioned table' end as type, pg_size_pretty(pg_total_relation_size(c.oid)) as size
from pg_class c join pg_namespace n on n.oid = c.relnamespace
where c.relkind in ('r','p') and n.nspname not in ('pg_catalog','information_schema') and n.nspname !~ '^pg_toast'${arg ? ` and c.relname ~ '${arg}'` : ""}
order by 1, 2`,
      };
    case "\\dv":
      return { sql: `select table_schema as schema, table_name as name from information_schema.views where table_schema not in ('pg_catalog','information_schema') order by 1,2` };
    case "\\dn":
      return { sql: `select nspname as name, pg_get_userbyid(nspowner) as owner from pg_namespace where nspname !~ '^pg_' and nspname <> 'information_schema' order by 1` };
    case "\\l":
      return { sql: `select datname as name, pg_get_userbyid(datdba) as owner, pg_encoding_to_char(encoding) as encoding, pg_size_pretty(pg_database_size(datname)) as size from pg_database where not datistemplate order by 1` };
    case "\\du":
      return { sql: `select rolname as role, rolsuper as superuser, rolreplication as replication, rolcanlogin as login from pg_roles where rolname !~ '^pg_' order by 1` };
    case "\\d": {
      if (!arg) return metaCommand("\\dt");
      const [s, t] = arg.includes(".") ? arg.split(".") : ["", arg];
      return {
        sql: `select a.attname as column, format_type(a.atttypid, a.atttypmod) as type, case when a.attnotnull then 'not null' else '' end as nullable, coalesce(pg_get_expr(d.adbin, d.adrelid), '') as default
from pg_attribute a join pg_class c on c.oid = a.attrelid join pg_namespace n on n.oid = c.relnamespace
left join pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum
where c.relname = '${t}' ${s ? `and n.nspname = '${s}'` : "and pg_table_is_visible(c.oid)"} and a.attnum > 0 and not a.attisdropped order by a.attnum`,
      };
    }
    case "\\conninfo":
      return { sql: `select current_database() as database, current_user as "user", current_setting('server_version') as server, pg_is_in_recovery() as standby, current_setting('transaction_read_only') as read_only` };
    case "\\?":
    case "help":
      return { text: HELP };
    default:
      return cmd.startsWith("\\") ? { text: `unknown command ${cmd}; type \\? for help` } : null;
  }
}

export const HELP = `SQL        any statement; end it with ; (Shift+Enter for a new line)
\\dt [pat]  tables          \\d name   columns of a table
\\dv        views           \\dn       schemas
\\l         databases       \\du       roles
\\conninfo  this session    clear     clear the screen
oredb wal-dump [--limit N] [--start X/Y] [--seconds S]   stream WAL records (replication connections)
oredb mirror schema.table [...] [--seconds S]           mirror tables and print each change
oredb explain <Assay query>                             show the plan of a log query
Up/Down    history         Ctrl+C    stop a running stream`;
