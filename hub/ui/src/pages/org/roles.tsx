import { useEffect, useState } from "react";
import { Lock, Plus } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { ConfirmButton, Loading, useAction } from "@/components/app/kit";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { call } from "@/lib/api";
import { useData } from "@/lib/data";
import { useOrg } from "@/lib/session";

type P = Record<string, string[]>;
type RoleRow = { id?: string; name: string; builtin?: boolean; permission: P; members: number };

/** Labels for the permission editor (from the old web/src/lib/permissions.ts). */
const permissionHelp: Record<string, { title: string; actions: Record<string, string> }> = {
  environment: { title: "Environments", actions: { create: "Create", update: "Rename", delete: "Delete" } },
  connection: {
    title: "Database connections",
    actions: { create: "Add", update: "Edit", delete: "Delete", use: "Use in the console (without seeing the password)" },
  },
  agent: { title: "Agents", actions: { create: "Create and replace tokens", delete: "Delete" } },
  query: { title: "SQL", actions: { run: "Run read-only queries", write: "Run statements that change data" } },
  oredb: { title: "oredb", actions: { wal: "Read the WAL stream", mirror: "Mirror tables" } },
  logs: { title: "Logs", actions: { read: "Search", ingest: "Manage ingest keys", manage: "Retention and compaction" } },
  ore: { title: "Ore", actions: { run: "Build and run Ore programs" } },
  member: { title: "Members", actions: { create: "Add", update: "Change roles", delete: "Remove" } },
  invitation: { title: "Invitations", actions: { create: "Invite", cancel: "Cancel" } },
  organization: { title: "Organization", actions: { update: "Edit settings", delete: "Delete" } },
  ac: { title: "Roles", actions: { create: "Create", read: "View", update: "Edit", delete: "Delete" } },
};

export default function RolesPage() {
  const ctx = useOrg();
  const slug = ctx.org.slug;
  const allowed = ctx.can("ac", "read") || ctx.can("ac", "create");
  const { data, error } = useData<{ roles: RoleRow[]; groups: { name: string; actions: string[] }[] }>(allowed ? `/o/${slug}/roles` : null);
  useEffect(() => {
    document.title = "Roles · Ore Hub";
  }, []);
  return (
    <>
      <PageHeader title="Roles" description="What each role may do. Give members several roles to combine them." />
      {!allowed ? (
        <PageBody>
          <p className="text-sm text-muted-foreground">You don&apos;t have access to roles in this organization.</p>
        </PageBody>
      ) : !data ? (
        <Loading error={error} />
      ) : (
        <PageBody>
          <Roles
            slug={slug}
            statement={Object.fromEntries(data.groups.filter((g) => g.name !== "team").map((g) => [g.name, g.actions]))}
            builtin={data.roles.filter((r) => r.builtin)}
            custom={data.roles.filter((r) => !r.builtin)}
            can={{ create: ctx.can("ac", "create"), update: ctx.can("ac", "update"), delete: ctx.can("ac", "delete") }}
          />
        </PageBody>
      )}
    </>
  );
}

function Roles({ slug, statement, builtin, custom, can }: { slug: string; statement: P; builtin: RoleRow[]; custom: RoleRow[]; can: { create: boolean; update: boolean; delete: boolean } }) {
  const { run, pending } = useAction();
  const [editing, setEditing] = useState<RoleRow | null>(null);
  const groups = Object.keys(statement);
  const all = [...builtin, ...custom];
  return (
    <>
      <div className="mb-4 flex items-center justify-between gap-4">
        <p className="text-sm text-muted-foreground">Built-in roles are fixed. Custom roles have exactly the permissions you tick.</p>
        {can.create && (
          <Button onClick={() => setEditing({ name: "", permission: {}, members: 0 })}>
            <Plus /> New role
          </Button>
        )}
      </div>
      <div className="overflow-x-auto rounded-lg border bg-card">
        <table className="w-full text-sm">
          <thead>
            <tr className="border-b text-left">
              <th className="sticky left-0 bg-card px-4 py-3 font-medium">Permission</th>
              {all.map((r) => (
                <th key={r.name} className="px-3 py-3 text-center font-medium">
                  <span className="inline-flex items-center gap-1">
                    {!r.id && <Lock className="size-3 text-muted-foreground" aria-label="built-in" />}
                    {r.name}
                  </span>
                  <span className="block text-xs font-normal text-muted-foreground">{r.members} member{r.members === 1 ? "" : "s"}</span>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {groups.map((g) =>
              statement[g].map((a, i) => (
                <tr key={`${g}:${a}`} className={i === 0 ? "border-t" : ""}>
                  <td className="sticky left-0 bg-card px-4 py-1.5">
                    {i === 0 && <span className="mr-2 font-medium">{permissionHelp[g]?.title ?? g}</span>}
                    <span className="text-muted-foreground">{permissionHelp[g]?.actions[a] ?? a}</span>
                  </td>
                  {all.map((r) => (
                    <td key={r.name} className="px-3 py-1.5 text-center">
                      {r.permission?.[g]?.includes(a) ? <span className="text-primary" aria-label="allowed">●</span> : <span className="text-border" aria-label="not allowed">·</span>}
                    </td>
                  ))}
                </tr>
              )),
            )}
            {custom.length > 0 && (
              <tr className="border-t">
                <td className="sticky left-0 bg-card px-4 py-2" />
                {all.map((r) => (
                  <td key={r.name} className="px-2 py-2 text-center">
                    {r.id && (
                      <span className="inline-flex gap-1">
                        {can.update && <Button variant="ghost" size="xs" onClick={() => setEditing(r)}>Edit</Button>}
                        {can.delete && (
                          <ConfirmButton
                            size="xs"
                            title={`Delete ${r.name}?`}
                            description="Roles that members still have can't be deleted."
                            confirm="Delete role"
                            onConfirm={() => run(() => call("DELETE", `/o/${slug}/roles/${r.id}`), "Role deleted")}
                          >
                            Delete
                          </ConfirmButton>
                        )}
                      </span>
                    )}
                  </td>
                ))}
              </tr>
            )}
          </tbody>
        </table>
      </div>
      {editing && (
        <RoleDialog
          role={editing}
          groups={groups}
          statement={statement}
          pending={pending}
          onClose={() => setEditing(null)}
          onSave={(name, permission) =>
            run(
              () => (editing.id ? call("PUT", `/o/${slug}/roles/${editing.id}`, { name, permission }) : call("POST", `/o/${slug}/roles`, { name, permission })),
              "Role saved",
              () => setEditing(null),
            )
          }
        />
      )}
    </>
  );
}

function RoleDialog({ role, groups, statement, onClose, onSave, pending }: { role: RoleRow; groups: string[]; statement: P; onClose: () => void; onSave: (n: string, p: P) => void; pending: boolean }) {
  const [name, setName] = useState(role.name);
  const [perm, setPerm] = useState<P>(role.permission ?? {});
  const toggle = (g: string, a: string, on: boolean) => setPerm({ ...perm, [g]: on ? [...(perm[g] ?? []), a] : (perm[g] ?? []).filter((x) => x !== a) });
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-h-[90svh] overflow-y-auto sm:max-w-2xl">
        <form
          className="space-y-5"
          onSubmit={(e) => {
            e.preventDefault();
            onSave(name, perm);
          }}
        >
          <DialogHeader>
            <DialogTitle>{role.id ? `Edit ${role.name}` : "New role"}</DialogTitle>
            <DialogDescription>For example an analyst who may query and search logs but not manage connections.</DialogDescription>
          </DialogHeader>
          <div className="max-w-xs space-y-1.5">
            <Label htmlFor="role-name">Name</Label>
            <Input id="role-name" value={name} onChange={(e) => setName(e.target.value)} placeholder="analyst" required pattern="[a-z][a-z0-9\-]{1,30}" />
          </div>
          <div className="grid gap-x-8 gap-y-5 sm:grid-cols-2">
            {groups.map((g) => (
              <fieldset key={g}>
                <legend className="mb-1.5 text-sm font-medium">{permissionHelp[g]?.title ?? g}</legend>
                {statement[g].map((a) => (
                  <label key={a} className="flex items-start gap-2.5 py-0.5 text-sm">
                    <Checkbox checked={!!perm[g]?.includes(a)} onCheckedChange={(c) => toggle(g, a, !!c)} className="mt-0.5" />
                    <span>{permissionHelp[g]?.actions[a] ?? a}</span>
                  </label>
                ))}
              </fieldset>
            ))}
          </div>
          <DialogFooter>
            <Button type="submit" disabled={pending}>Save role</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
