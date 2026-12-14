import { useEffect, useState } from "react";
import { Link } from "@/lib/next";
import { CheckCircle2, KeyRound, Loader2, Plus, Server, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Badge } from "@/components/ui/badge";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { ConfirmButton, CopyButton, Empty, Loading, useAction } from "@/components/app/kit";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { call } from "@/lib/api";
import { useData } from "@/lib/data";
import { useOrg } from "@/lib/session";
import { ago } from "@/lib/format";

export type Agent = {
  id: string;
  name: string;
  prefix: string;
  hostname: string | null;
  version: string | null;
  lastSeenAt: number | null;
  onlineSince?: number;
  online: boolean;
  allow: string[];
  connections: number;
  createdAt: number;
  createdBy: string | null;
};
export type AgentList = { agents: Agent[]; canCreate: boolean; canDelete: boolean };
type NewToken = { id: string; name: string; token: string };

const INSTALL = "go install github.com/EV-OD/ore/hub/cmd/orehub@latest";

export default function AgentsPage() {
  const ctx = useOrg();
  const slug = ctx.org.slug;
  const allowed = ctx.can("agent", "create") || ctx.can("agent", "delete") || ctx.can("connection", "create") || ctx.can("connection", "update");
  const d = useData<AgentList>(allowed ? `/o/${slug}/agents` : null);
  const [creating, setCreating] = useState(false);
  const [setup, setSetup] = useState<NewToken | null>(null);
  const { run, pending } = useAction();
  useEffect(() => void (document.title = "Agents · Ore Hub"), []);
  // refresh while the page is open, so status follows agents starting and stopping
  const reload = d.reload;
  useEffect(() => {
    if (!allowed) return;
    const t = setInterval(reload, setup ? 2000 : 10000);
    return () => clearInterval(t);
  }, [allowed, reload, setup]);

  return (
    <>
      <PageHeader
        title="Agents"
        description="Reach databases Ore Hub can't: on a laptop, an office network or a private cloud network. The agent connects out to the Hub, so no ports need opening."
        actions={
          d.data?.canCreate && (
            <Button onClick={() => setCreating(true)}>
              <Plus /> New agent
            </Button>
          )
        }
      />
      <PageBody>
        {!allowed ? (
          <p className="text-sm text-muted-foreground">You need permission to manage agents or connections.</p>
        ) : !d.data ? (
          <Loading error={d.error} />
        ) : d.data.agents.length === 0 ? (
          <Empty title="No agents yet" action={d.data.canCreate && <Button onClick={() => setCreating(true)}>New agent</Button>}>
            Create an agent, run the command it shows on a machine that can reach your database, then add connections that go through it.
          </Empty>
        ) : (
          <ul className="divide-y rounded-lg border">
            {d.data.agents.map((a) => (
              <li key={a.id} className="flex flex-wrap items-center gap-x-4 gap-y-2 px-4 py-3">
                <Server className="size-4 text-muted-foreground" />
                <div className="min-w-[16rem] flex-1">
                  <p className="flex items-center gap-2 font-medium">
                    {a.name}
                    <Status agent={a} />
                  </p>
                  <p className="text-xs text-muted-foreground">
                    {a.online
                      ? `On ${a.hostname || "an unnamed machine"}${a.version ? `, orehub ${a.version}` : ""}, connected ${ago(a.onlineSince!)}. Reaches ${a.allow.join(", ")}.`
                      : a.lastSeenAt
                        ? `Last seen ${ago(a.lastSeenAt)}${a.hostname ? ` on ${a.hostname}` : ""}.`
                        : `Never connected. Token ${a.prefix}…`}
                  </p>
                </div>
                <span className="text-xs text-muted-foreground">
                  {a.connections} connection{a.connections === 1 ? "" : "s"}
                </span>
                <div className="flex gap-1">
                  {d.data!.canCreate && (
                    <ConfirmButton
                      title={`Replace the token of ${a.name}?`}
                      description="The old token stops working at once and the running agent disconnects. You get a new command to start it again."
                      confirm="Replace token"
                      variant="ghost"
                      onConfirm={() => run(() => call<NewToken>("POST", `/o/${slug}/agents/${a.id}/token`), undefined, setSetup)}
                    >
                      <KeyRound /> <span className="sr-only sm:not-sr-only">New token</span>
                    </ConfirmButton>
                  )}
                  {d.data!.canDelete && (
                    <ConfirmButton
                      title={`Delete ${a.name}?`}
                      description={
                        a.connections > 0
                          ? `${a.connections} connection(s) go through this agent. Delete them or move them to another agent first.`
                          : "The agent disconnects and its token stops working. This can't be undone."
                      }
                      confirm="Delete agent"
                      onConfirm={() => run(() => call("DELETE", `/o/${slug}/agents/${a.id}`), "Agent deleted")}
                    >
                      <Trash2 /> <span className="sr-only">Delete</span>
                    </ConfirmButton>
                  )}
                </div>
              </li>
            ))}
          </ul>
        )}
      </PageBody>
      {creating && (
        <Dialog open onOpenChange={(o) => !o && setCreating(false)}>
          <DialogContent>
            <form
              className="space-y-4"
              onSubmit={(e) => {
                e.preventDefault();
                const name = String(new FormData(e.currentTarget).get("name"));
                run(() => call<NewToken>("POST", `/o/${slug}/agents`, { name }), undefined, (r) => {
                  setCreating(false);
                  setSetup(r);
                });
              }}
            >
              <DialogHeader>
                <DialogTitle>New agent</DialogTitle>
                <DialogDescription>Name it after where it runs. Next you get the command to start it.</DialogDescription>
              </DialogHeader>
              <div className="space-y-1.5">
                <Label htmlFor="agent-name">Name</Label>
                <Input id="agent-name" name="name" required autoFocus placeholder="office network" maxLength={60} />
              </div>
              <DialogFooter>
                <Button type="submit" disabled={pending}>Create agent</Button>
              </DialogFooter>
            </form>
          </DialogContent>
        </Dialog>
      )}
      {setup && <SetupDialog slug={slug} setup={setup} agent={d.data?.agents.find((a) => a.id === setup.id)} onClose={() => setSetup(null)} />}
    </>
  );
}

function Status({ agent: a }: { agent: Agent }) {
  return a.online ? (
    <Badge variant="secondary" className="gap-1.5">
      <span className="size-1.5 rounded-full bg-emerald-500" aria-hidden /> online
    </Badge>
  ) : (
    <Badge variant="outline" className="gap-1.5 text-muted-foreground">
      <span className="size-1.5 rounded-full bg-muted-foreground" aria-hidden /> offline
    </Badge>
  );
}

/** The command to start an agent, shown once with its token, then live status until it connects. */
function SetupDialog({ slug, setup, agent, onClose }: { slug: string; setup: NewToken; agent?: Agent; onClose: () => void }) {
  const cmd = `ORE_AGENT_TOKEN=${setup.token} orehub agent --hub ${window.location.origin}`;
  const online = agent?.online && (agent.onlineSince ?? 0) > 0;
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>Start {setup.name}</DialogTitle>
          <DialogDescription>
            Run this on a machine that can reach your database. The token is shown only now: copy the command before closing.
          </DialogDescription>
        </DialogHeader>
        <ol className="space-y-4 text-sm">
          <li className="space-y-1.5">
            <p className="font-medium">1. Install orehub there, if it isn&apos;t yet (needs Go 1.27)</p>
            <Command text={INSTALL} />
          </li>
          <li className="space-y-1.5">
            <p className="font-medium">2. Start the agent</p>
            <Command text={cmd} />
            <p className="text-xs text-muted-foreground">
              It reaches only its own machine (localhost) unless you allow more: add{" "}
              <code className="font-mono">--allow db.internal:5432</code> for another host. Keep it running, for example as a systemd
              service; it reconnects by itself.
            </p>
          </li>
          <li className="space-y-1.5">
            <p className="font-medium">3. Add a connection through it</p>
            {online ? (
              <p className="flex items-center gap-2 text-emerald-600 dark:text-emerald-400">
                <CheckCircle2 className="size-4" /> Connected from {agent!.hostname || "its machine"}.
              </p>
            ) : (
              <p className="flex items-center gap-2 text-muted-foreground">
                <Loader2 className="size-4 animate-spin" /> Waiting for the agent to connect…
              </p>
            )}
          </li>
        </ol>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>Close</Button>
          {online ? (
            <Button render={<Link href={`/app/o/${slug}/environments?agent=${setup.id}`} />}>Add a connection</Button>
          ) : (
            <Button disabled>Add a connection</Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function Command({ text }: { text: string }) {
  return (
    <div className="flex items-start gap-2">
      <code className="block min-w-0 flex-1 break-all rounded-md bg-code px-3 py-2 font-mono text-xs text-code-foreground">{text}</code>
      <CopyButton text={text} />
    </div>
  );
}
