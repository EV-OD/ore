import { ApiError, api } from "@/lib/api";

export type Field = { name: string; type: number; typeName: string };
export type StmtResult = {
  statement: number;
  command: string;
  /** null when only the first rows were read (there are more) */
  rowCount: number | null;
  fields: Field[];
  rows: unknown[][];
  truncated: boolean;
  ms: number;
};
export type RunError = { message: string; code?: string; detail?: string; hint?: string; position?: number; statement: number };
export type Notice = { severity: string; message: string; detail?: string; hint?: string };
export type TxStatus = "idle" | "transaction" | "failed";
export type RunOutput = {
  results: StmtResult[];
  error: RunError | null;
  notices: Notice[];
  statements: number;
  ms: number;
  txStatus: TxStatus;
  readOnly: boolean;
  closed?: boolean;
};
export type SessionInfo = {
  id: string;
  readOnly: boolean;
  txStatus: TxStatus;
  server: string;
  database: string;
  user: string;
  idleTimeoutSec: number;
  maxRows: number;
};

const failed = (message: string): RunOutput => ({
  results: [], error: { message, statement: 0 }, notices: [], statements: 0, ms: 0, txStatus: "idle", readOnly: true,
});

/**
 * One server-side SQL session (one PostgreSQL connection): transactions, SET
 * and temp tables last across runs, like psql. Closed after 15 idle minutes.
 */
export class SqlSession {
  info: SessionInfo | null = null;
  private opening: Promise<SessionInfo> | null = null;
  private tx: TxStatus = "idle";

  constructor(private slug: string, private connectionId: string) {}

  private get base() {
    return `/o/${this.slug}/sql/sessions`;
  }

  open(): Promise<SessionInfo> {
    this.opening ??= api<SessionInfo>("POST", this.base, { connectionId: this.connectionId }).then(
      (info) => {
        this.info = info;
        this.tx = info.txStatus;
        return info;
      },
      (e) => {
        this.opening = null;
        throw e;
      },
    );
    return this.opening;
  }

  /** runs a script; if the server closed the session, opens a new one (and says so) */
  async run(sql: string, maxRows: number): Promise<RunOutput> {
    let info: SessionInfo;
    try {
      info = await this.open();
    } catch (e) {
      return failed((e as Error).message);
    }
    try {
      const out = await api<RunOutput>("POST", `${this.base}/${info.id}/run`, { sql, maxRows });
      this.tx = out.txStatus;
      if (out.closed) this.reset();
      return out;
    } catch (e) {
      if (e instanceof ApiError && e.status === 404 && /session has ended/.test(e.message)) {
        const hadTx = this.tx !== "idle";
        this.reset();
        if (hadTx) {
          await this.open().catch(() => null);
          return failed("The session ended (idle too long), so its open transaction was rolled back. A new session is open: run again.");
        }
        const out = await this.run(sql, maxRows);
        out.notices.unshift({ severity: "INFO", message: "The previous session had ended (idle too long); this ran in a new one." });
        return out;
      }
      return failed((e as Error).message);
    }
  }

  cancel() {
    if (this.info) void api("POST", `${this.base}/${this.info.id}/cancel`).catch(() => null);
  }

  get txStatus() {
    return this.tx;
  }

  private reset() {
    this.info = null;
    this.opening = null;
    this.tx = "idle";
  }

  /** closes it on the server; keepalive so it also works while the page unloads */
  close() {
    const id = this.info?.id;
    this.reset();
    if (id) void fetch(`/api${this.base}/${id}`, { method: "DELETE", keepalive: true, credentials: "same-origin" }).catch(() => null);
  }
}

// ------------------------------------------------------------------ schema

export type Column = { name: string; type: string; notNull: boolean; default?: string; pk?: boolean };
export type Relation = {
  schema: string;
  name: string;
  kind: "table" | "view" | "matview" | "foreign" | "partitioned";
  rows: number;
  bytes: number;
  comment?: string;
  columns: Column[];
  indexes: string[];
};
export type Func = { schema: string; name: string; args: string; result: string; kind: string };
export type Schema = { schemas: string[]; searchPath: string[]; relations: Relation[]; functions: Func[]; truncated: boolean };

export const loadSchema = (slug: string, connectionId: string) =>
  api<Schema>("GET", `/o/${slug}/sql/schema?connection=${encodeURIComponent(connectionId)}`);

/** quotes a name when PostgreSQL would fold or reject it bare */
export const ident = (name: string) => (/^[a-z_][a-z0-9_$]*$/.test(name) ? name : `"${name.replace(/"/g, '""')}"`);

/** schema.name, without the schema when it is first on the search path */
export function relName(r: { schema: string; name: string }, searchPath: string[]) {
  return searchPath[0] === r.schema ? ident(r.name) : `${ident(r.schema)}.${ident(r.name)}`;
}
