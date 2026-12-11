"use client";
import { useState } from "react";
import { Lock, Plus } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { ConfirmButton, useAction } from "@/components/app/kit";
import { deleteRole, saveRole } from "@/server/actions/org";
import { permissionHelp } from "@/lib/permissions";

type P = Record<string, string[]>;
type RoleRow = { id?: string; name: string; permission: P; members: number };

export function Roles({ slug, statement, builtin, custom, can }: { slug: string; statement: P; builtin: RoleRow[]; custom: RoleRow[]; can: { create: boolean; update: boolean; delete: boolean } }) {
  const { run, pending } = useAction();
  const [editing, setEditing] = useState<RoleRow | null>(null);
  const groups = Object.keys(statement).filter((g) => g !== "team");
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
                      {r.permission[g]?.includes(a) ? <span className="text-primary" aria-label="allowed">●</span> : <span className="text-border" aria-label="not allowed">·</span>}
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
                            onConfirm={() => run(() => deleteRole(slug, r.id!), "Role deleted")}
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
          onSave={(name, permission) => run(() => saveRole(slug, { name, permission }, editing.id), "Role saved", () => setEditing(null))}
        />
      )}
    </>
  );
}

function RoleDialog({ role, groups, statement, onClose, onSave, pending }: { role: RoleRow; groups: string[]; statement: P; onClose: () => void; onSave: (n: string, p: P) => void; pending: boolean }) {
  const [name, setName] = useState(role.name);
  const [perm, setPerm] = useState<P>(role.permission);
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
