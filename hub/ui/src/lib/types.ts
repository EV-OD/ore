export type Perms = Partial<Record<string, string[]>>;

export type PublicConnection = {
  id: string;
  environmentId: string;
  name: string;
  database: string;
  replication: boolean;
  readOnly: boolean;
  hasPassword: boolean;
  captureTables: string[];
  captureSnapshot: boolean;
  agentId: string; // "" when the Hub dials the database itself
  host?: string;
  port?: number;
  username?: string;
  sslmode?: string;
};

export type CaptureStatus = {
  id: string;
  state: "starting" | "running" | "retrying" | "stopped";
  since: number | null;
  stored: number;
  lastCommit: number | null;
  lastLsn: string | null;
  pending: number;
  error: string | null;
  restarts: number;
  retryAt: number | null;
};

export type EngineInfo = { host: string; targets: string[]; defaultTarget: string; sandbox: string };
