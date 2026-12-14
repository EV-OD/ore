import { useEffect, useState } from "react";
import { Link, useRouter, useSearchParams } from "@/lib/next";
import type { Agent, AgentList } from "./agents";
import { toast } from "sonner";
import { History, Plug, Plus, Radio, Server, ShieldCheck, Trash2, Pencil, SquareTerminal } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Badge } from "@/components/ui/badge";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { ConfirmButton, Empty, Loading, selectClass, useAction } from "@/components/app/kit";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { call } from "@/lib/api";
import { refresh, useData } from "@/lib/data";
import { useOrg } from "@/lib/session";
import type { CaptureStatus, PublicConnection } from "@/lib/types";
import { ago, num } from "@/lib/format";
import { Textarea } from "@/components/ui/textarea";

type Env = { id: string; name: string; description: string | null };
type ConnInput = {
  environmentId: string; agentId: string; name: string; host: string; port: number | string; database: string; username: string;
  password: string; sslmode: "disable" | "prefer" | "require" | "verify-full"; replication: boolean; readOnly: boolean;
};
type TestResult = { version: string; standby: boolean; walLevel: string; ms: number };

const createEnvironment = (slug: string, v: { name: string; description: string }) => call("POST", `/o/${slug}/environments`, v);
const deleteEnvironment = (slug: string, id: string) => call("DELETE", `/o/${slug}/environments/${id}`);
const saveConnection = (slug: string, v: ConnInput, id?: string) => call(id ? "PUT" : "POST", `/o/${slug}/connections${id ? `/${id}` : ""}`, v);
const deleteConnection = (slug: string, id: string) => call("DELETE", `/o/${slug}/connections/${id}`);
const testConnection = (slug: string, input: ConnInput | null, id?: string) => call<TestResult>("POST", `/o/${slug}/connections/test`, { id, input });
const setCapture = (slug: string, id: string, v: { tables: string[]; snapshot: boolean }) => call("PUT", `/o/${slug}/connections/${id}/capture`, v);

export default function EnvironmentsPage() {
  const ctx = useOrg();
  const slug = ctx.org.slug;
  const d = useData<{ environments: Env[]; connections: PublicConnection[]; capture: Record<string, CaptureStatus> }>(`/o/${slug}/connections`);
  const canEdit = ctx.can("connection", "create") || ctx.can("connection", "update");
  const agents = useData<AgentList>(canEdit ? `/o/${slug}/agents` : null);
  useEffect(() => void (document.title = "Environments · Ore Hub"), []);
  return (
    <>
      <PageHeader title="Environments" description="Database connections, grouped by where they run. Passwords are encrypted and never shown." />
      <PageBody>
        {!d.data ? (
          <Loading error={d.error} />
        ) : (
          <Environments
            slug={slug}
            envs={d.data.environments}
            conns={d.data.connections}
            capture={d.data.capture}
            agents={agents.data?.agents ?? []}
            canSearchLogs={ctx.can("logs", "read")}
            can={{
              envCreate: ctx.can("environment", "create"),
              envDelete: ctx.can("environment", "delete"),
              connCreate: ctx.can("connection", "create"),
              connUpdate: ctx.can("connection", "update"),
              connDelete: ctx.can("connection", "delete"),
              connUse: ctx.can("connection", "use"),
            }}
          />
        )}
      </PageBody>
    </>
  );
}
type Can = { envCreate: boolean; envDelete: boolean; connCreate: boolean; connUpdate: boolean; connDelete: boolean; connUse: boolean };

function Environments({
  slug, envs, conns, can, capture, canSearchLogs, agents,
}: { slug: string; envs: Env[]; conns: PublicConnection[]; can: Can; capture: Record<string, CaptureStatus>; canSearchLogs: boolean; agents: Agent[] }) {
  const { run, pending } = useAction();
  const [newEnv, setNewEnv] = useState(false);
  const [editing, setEditing] = useState<{ envId: string; conn?: PublicConnection; agentId?: string } | null>(null);
  // ?agent=<id> (from the agent setup dialog): add a connection through that agent
  const sp = useSearchParams();
  const router = useRouter();
  const viaAgent = sp.get("agent");
  useEffect(() => {
    if (viaAgent && can.connCreate && envs.length > 0) {
      setEditing({ envId: envs[0].id, agentId: viaAgent });
      router.replace(`/app/o/${slug}/environments`);
    }
  }, [viaAgent, can.connCreate, envs, router, slug]);
  const agentName = (id: string) => agents.find((a) => a.id === id);
  const [capturing, setCapturing] = useState<PublicConnection | null>(null);
  // capture status comes from the engine: refresh it while any capture is on
  const anyCapture = conns.some((c) => c.captureTables.length);
  useEffect(() => {
    if (!anyCapture) return;
    const t = setInterval(refresh, 10_000);
    return () => clearInterval(t);
  }, [anyCapture]);
  const test = (id: string) =>
    run(() => testConnection(slug, null, id), undefined, (r) =>
      toast.success(`Connected in ${r.ms} ms`, { description: `${r.version}${r.standby ? ", standby" : ""}, wal_level=${r.walLevel}` }),
    );
  return (
    <div className="space-y-10">
      {can.envCreate && (
        <div className="flex justify-end">
          <Button onClick={() => setNewEnv(true)}>
            <Plus /> New environment
          </Button>
        </div>
      )}
      {envs.length === 0 && (
        <Empty title="No environments yet" action={can.envCreate && <Button onClick={() => setNewEnv(true)}>New environment</Button>}>
          {can.envCreate ? "Start with one, like production or staging, then add its database connections." : "An admin adds environments and connections. Ask them for access."}
        </Empty>
      )}
      {envs.map((e) => {
        const list = conns.filter((c) => c.environmentId === e.id);
        return (
          <section key={e.id}>
            <div className="flex items-end justify-between gap-4 border-b pb-2">
              <div>
                <h2 className="text-lg font-semibold">{e.name}</h2>
                {e.description && <p className="text-sm text-muted-foreground">{e.description}</p>}
              </div>
              <div className="flex gap-1">
                {can.connCreate && (
                  <Button variant="outline" size="sm" onClick={() => setEditing({ envId: e.id })}>
                    <Plus /> Connection
                  </Button>
                )}
                {can.envDelete && (
                  <ConfirmButton
                    title={`Delete ${e.name}?`}
                    description={`Its ${list.length} connection(s) are deleted too. This can't be undone.`}
                    confirm="Delete environment"
                    onConfirm={() => run(() => deleteEnvironment(slug, e.id), "Environment deleted")}
                  >
                    <Trash2 /> <span className="sr-only">Delete environment</span>
                  </ConfirmButton>
                )}
              </div>
            </div>
            {list.length === 0 ? (
              <p className="py-4 text-sm text-muted-foreground">No connections in this environment.</p>
            ) : (
              <ul className="divide-y">
                {list.map((c) => (
                  <li key={c.id} className="flex flex-wrap items-center gap-x-4 gap-y-2 py-3">
                    <Plug className="size-4 text-muted-foreground" />
                    <div className="min-w-[14rem] flex-1">
                      <p className="font-medium">{c.name}</p>
                      <p className="truncate font-mono text-xs text-muted-foreground">
                        {"host" in c ? `${c.username}@${c.host}:${c.port}/${c.database}` : `database ${c.database}`}
                      </p>
                      {c.captureTables.length > 0 && <CaptureLine slug={slug} conn={c} status={capture[c.id]} canSearchLogs={canSearchLogs} />}
                    </div>
                    <div className="flex gap-1.5">
                      {c.agentId && <AgentBadge agent={agentName(c.agentId)} />}
                      {c.readOnly ? <Badge variant="secondary"><ShieldCheck /> read-only</Badge> : <Badge variant="outline">read-write</Badge>}
                      {c.replication && <Badge variant="secondary"><Radio /> replication</Badge>}
                    </div>
                    <div className="flex gap-1">
                      {can.connUse && (
                        <>
                          <Button variant="ghost" size="sm" disabled={pending} onClick={() => test(c.id)}>Test</Button>
                          <Button variant="ghost" size="sm" render={<Link href={`/app/o/${slug}/console?c=${c.id}`} />}>
                            <SquareTerminal /> Console
                          </Button>
                        </>
                      )}
                      {can.connUpdate && c.replication && !c.agentId && (
                        <Button variant="ghost" size="sm" onClick={() => setCapturing(c)}>
                          <History /> Capture
                        </Button>
                      )}
                      {can.connUpdate && (
                        <Button variant="ghost" size="sm" onClick={() => setEditing({ envId: e.id, conn: c })}>
                          <Pencil /> <span className="sr-only">Edit</span>
                        </Button>
                      )}
                      {can.connDelete && (
                        <ConfirmButton
                          title={`Delete ${c.name}?`}
                          description="Members lose access to this database through Ore Hub. The database itself is not touched."
                          confirm="Delete connection"
                          onConfirm={() => run(() => deleteConnection(slug, c.id), "Connection deleted")}
                        >
                          <Trash2 /> <span className="sr-only">Delete</span>
                        </ConfirmButton>
                      )}
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </section>
        );
      })}
      <EnvDialog open={newEnv} onClose={() => setNewEnv(false)} slug={slug} />
      {capturing && <CaptureDialog key={capturing.id} slug={slug} conn={capturing} onClose={() => setCapturing(null)} />}
      {editing && <ConnDialog key={editing.conn?.id ?? editing.envId} slug={slug} envs={envs} agents={agents} init={editing} onClose={() => setEditing(null)} />}
    </div>
  );
}

function EnvDialog({ open, onClose, slug }: { open: boolean; onClose: () => void; slug: string }) {
  const { run, pending } = useAction();
  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <form
          onSubmit={(ev) => {
            ev.preventDefault();
            const f = new FormData(ev.currentTarget);
            run(() => createEnvironment(slug, { name: String(f.get("name")), description: String(f.get("description") ?? "") }), "Environment created", onClose);
          }}
          className="space-y-4"
        >
          <DialogHeader>
            <DialogTitle>New environment</DialogTitle>
            <DialogDescription>For example production, staging, or a customer&apos;s site.</DialogDescription>
          </DialogHeader>
          <div className="space-y-1.5">
            <Label htmlFor="env-name">Name</Label>
            <Input id="env-name" name="name" required autoFocus />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="env-desc">Description (optional)</Label>
            <Input id="env-desc" name="description" />
          </div>
          <DialogFooter>
            <Button type="submit" disabled={pending}>Create environment</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function AgentBadge({ agent }: { agent?: Agent }) {
  return (
    <Badge variant="outline" title={agent?.online ? "The agent is connected" : "The agent is offline: this connection doesn't work until it is started"}>
      <Server /> {agent ? agent.name : "agent"}
      <span className={`size-1.5 rounded-full ${agent?.online ? "bg-emerald-500" : "bg-muted-foreground"}`} aria-hidden />
    </Badge>
  );
}

function ConnDialog({
  slug, envs, agents, init, onClose,
}: { slug: string; envs: Env[]; agents: Agent[]; init: { envId: string; conn?: PublicConnection; agentId?: string }; onClose: () => void }) {
  const { run, pending } = useAction();
  const c = init.conn && "host" in init.conn ? init.conn : undefined;
  const [v, setV] = useState<ConnInput>({
    environmentId: init.envId,
    agentId: init.conn?.agentId ?? init.agentId ?? "",
    name: c?.name ?? "",
    host: c?.host ?? (init.agentId ? "localhost" : ""),
    port: c?.port ?? 5432,
    database: c?.database ?? "postgres",
    username: c?.username ?? "",
    password: "",
    sslmode: (c?.sslmode as ConnInput["sslmode"]) ?? "prefer",
    replication: init.conn?.replication ?? false,
    readOnly: init.conn?.readOnly ?? true,
  });
  const set = (k: keyof ConnInput) => (e: { currentTarget: HTMLInputElement | HTMLSelectElement }) => setV({ ...v, [k]: e.currentTarget.value });
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="sm:max-w-lg">
        <form
          className="space-y-4"
          onSubmit={(e) => {
            e.preventDefault();
            run(() => saveConnection(slug, v, init.conn?.id), init.conn ? "Connection saved" : "Connection added", onClose);
          }}
        >
          <DialogHeader>
            <DialogTitle>{init.conn ? `Edit ${init.conn.name}` : "Add a connection"}</DialogTitle>
            <DialogDescription>
              The password is encrypted before it is stored. Members with the connection:use permission can query through it without seeing it.
            </DialogDescription>
          </DialogHeader>
          <div className="grid grid-cols-6 gap-3">
            <Field className="col-span-6 sm:col-span-3" label="Name"><Input value={v.name} onChange={set("name")} required placeholder="orders primary" /></Field>
            <Field className="col-span-6 sm:col-span-3" label="Environment">
              <select className={selectClass} value={v.environmentId} onChange={set("environmentId")}>
                {envs.map((e) => <option key={e.id} value={e.id}>{e.name}</option>)}
              </select>
            </Field>
            <Field className="col-span-6" label="Reach the database">
              <select className={selectClass} value={v.agentId} onChange={set("agentId")}>
                <option value="">Directly from Ore Hub</option>
                {agents.map((a) => (
                  <option key={a.id} value={a.id}>
                    Through agent {a.name} ({a.online ? "online" : "offline"})
                  </option>
                ))}
              </select>
              <span className="block text-xs text-muted-foreground">
                {v.agentId ? (
                  "The host is looked up from the agent's machine: localhost is that machine."
                ) : (
                  <>
                    For a database the Hub can&apos;t reach, like one on your laptop,{" "}
                    <Link className="underline underline-offset-4" href={`/app/o/${slug}/agents`}>set up an agent</Link>.
                  </>
                )}
              </span>
            </Field>
            <Field className="col-span-4" label={v.agentId ? "Host (seen from the agent)" : "Host"}>
              <Input value={v.host} onChange={set("host")} required placeholder={v.agentId ? "localhost" : "db.internal"} />
            </Field>
            <Field className="col-span-2" label="Port"><Input value={String(v.port)} onChange={set("port")} inputMode="numeric" required /></Field>
            <Field className="col-span-3" label="Database"><Input value={v.database} onChange={set("database")} required /></Field>
            <Field className="col-span-3" label="User"><Input value={v.username} onChange={set("username")} required autoComplete="off" /></Field>
            <Field className="col-span-6 sm:col-span-4" label={init.conn?.hasPassword ? "Password (leave empty to keep the saved one)" : "Password"}>
              <Input type="password" value={v.password} onChange={set("password")} autoComplete="new-password" />
            </Field>
            <Field className="col-span-6 sm:col-span-2" label="SSL">
              <select className={selectClass} value={v.sslmode} onChange={set("sslmode")}>
                {["disable", "prefer", "require", "verify-full"].map((m) => <option key={m}>{m}</option>)}
              </select>
            </Field>
          </div>
          <div className="space-y-3 rounded-lg border p-3">
            <Toggle checked={v.readOnly} onChange={(b) => setV({ ...v, readOnly: b })} title="Read-only" text="Every session runs as read-only, whatever a member's role allows." />
            <Toggle
              checked={v.replication}
              onChange={(b) => setV({ ...v, replication: b })}
              title="Replication"
              text={`The user has the REPLICATION attribute, so oredb can stream WAL from this server (a standby works).${v.agentId ? " Capture and the oredb tools don't work through an agent yet." : ""}`}
            />
          </div>
          <DialogFooter className="gap-2">
            <Button
              type="button"
              variant="outline"
              disabled={pending}
              onClick={() =>
                run(() => testConnection(slug, v, init.conn?.id), undefined, (r) =>
                  toast.success(`Connected in ${r.ms} ms`, { description: `${r.version}${r.standby ? ", standby" : ""}` }),
                )
              }
            >
              Test
            </Button>
            <Button type="submit" disabled={pending}>{init.conn ? "Save connection" : "Add connection"}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function Field({ label, children, className }: { label: string; children: React.ReactNode; className?: string }) {
  return (
    <label className={`space-y-1.5 ${className ?? ""}`}>
      <span className="text-sm font-medium">{label}</span>
      {children}
    </label>
  );
}

function Toggle({ checked, onChange, title, text }: { checked: boolean; onChange: (b: boolean) => void; title: string; text: string }) {
  return (
    <label className="flex items-start gap-3">
      <Switch checked={checked} onCheckedChange={onChange} className="mt-0.5" />
      <span>
        <span className="text-sm font-medium">{title}</span>
        <span className="block text-xs text-muted-foreground">{text}</span>
      </span>
    </label>
  );
}

/** One line under a capturing connection: what the engine reports. */
function CaptureLine({ slug, conn, status: st, canSearchLogs }: { slug: string; conn: PublicConnection; status?: CaptureStatus; canSearchLogs: boolean }) {
  const tables = conn.captureTables.join(", ");
  const q = encodeURIComponent(`{source=pg, db=${conn.database}}`);
  let text: string;
  let bad = false;
  if (!st) text = `Capturing ${tables}: waiting for the engine to start it.`;
  else if (st.state === "starting") text = `Starting capture of ${tables} (copying the tables first).`;
  else if (st.state === "retrying") {
    bad = true;
    const at = st.retryAt ? new Date(st.retryAt).toLocaleTimeString("en", { hour12: false }) : "soon";
    text = `Capture stopped: ${st.error ?? "unknown error"}. Trying again at ${at}.`;
  } else {
    text = `Capturing ${tables}: ${num(st.stored)} changes stored${st.lastCommit ? `, last one committed ${ago(st.lastCommit / 1e6)}` : ", none yet"}.`;
    if (st.error) {
      bad = true;
      text += ` ${st.error}.`;
    }
  }
  return (
    <p className={`mt-1 flex flex-wrap items-center gap-x-2 text-xs ${bad ? "text-destructive" : "text-muted-foreground"}`}>
      <span className={`inline-block size-1.5 rounded-full ${bad ? "bg-destructive" : st?.state === "running" ? "bg-primary" : "bg-muted-foreground"}`} aria-hidden />
      <span>{text}</span>
      {canSearchLogs && (
        <Link className="underline underline-offset-4" href={`/app/o/${slug}/logs?q=${q}&since=1h`}>
          View changes
        </Link>
      )}
    </p>
  );
}

function CaptureDialog({ slug, conn, onClose }: { slug: string; conn: PublicConnection; onClose: () => void }) {
  const { run, pending } = useAction();
  const [tables, setTables] = useState(conn.captureTables.join("\n"));
  const [snapshot, setSnapshot] = useState(conn.captureSnapshot);
  const on = conn.captureTables.length > 0;
  const list = () => tables.split(/[\s,]+/).map((t) => t.trim()).filter(Boolean);
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="sm:max-w-lg">
        <form
          className="space-y-4"
          onSubmit={(e) => {
            e.preventDefault();
            run(() => setCapture(slug, conn.id, { tables: list(), snapshot }), on ? "Capture updated" : "Capture turned on", onClose);
          }}
        >
          <DialogHeader>
            <DialogTitle>Capture changes from {conn.name}</DialogTitle>
            <DialogDescription>
              Every committed insert, update and delete in these tables is stored in this organization&apos;s logs, with its commit
              time and the old and new values. Search them on the Logs page with <code className="font-mono">{`{source=pg, table=public.orders}`}</code>.
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-1.5">
            <Label htmlFor="cap-tables">Tables</Label>
            <Textarea id="cap-tables" value={tables} onChange={(e) => setTables(e.target.value)} rows={4} className="font-mono" placeholder={"public.orders\npublic.order_items"} required />
            <p className="text-xs text-muted-foreground">One schema.table per line. The engine keeps a copy of each table in memory, so start with small and medium tables.</p>
          </div>
          <div className="rounded-lg border p-3">
            <Toggle
              checked={snapshot}
              onChange={setSnapshot}
              title="Store a snapshot on start"
              text="Each time capture starts, also store every existing row (op=snapshot). Changes made while capture was stopped are not recorded, so this gives you a fresh baseline."
            />
          </div>
          <DialogFooter className="gap-2">
            {on && (
              <Button type="button" variant="outline" disabled={pending} onClick={() => run(() => setCapture(slug, conn.id, { tables: [], snapshot: false }), "Capture turned off", onClose)}>
                Turn off
              </Button>
            )}
            <Button type="submit" disabled={pending}>{pending ? "Checking tables…" : on ? "Save" : "Turn on capture"}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
