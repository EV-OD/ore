import { useEffect, useState } from "react";
import { UserPlus, Trash2 } from "lucide-react";
import { Avatar, AvatarFallback } from "@/components/ui/avatar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { ConfirmButton, Loading, SecretOnce, useAction } from "@/components/app/kit";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { call } from "@/lib/api";
import { useData } from "@/lib/data";
import { useOrg } from "@/lib/session";
import { ago } from "@/lib/format";

type M = { id: string; role: string; createdAt: number; userId: string; name: string; email: string; banned: boolean | null };
type RoleInfo = { id?: string; name: string; builtin: boolean; permission: Record<string, string[]>; members: number };

const roleHelp: Record<string, string> = {
  owner: "everything, including deleting the organization",
  admin: "everything except deleting the organization",
  member: "use connections, run read-only SQL, search logs, run Ore",
  viewer: "search logs",
};

export default function MembersPage() {
  const ctx = useOrg();
  const slug = ctx.org.slug;
  const { data, error } = useData<{ members: M[]; roles: RoleInfo[]; me: string }>(`/o/${slug}/members`);
  useEffect(() => {
    document.title = "Members · Ore Hub";
  }, []);
  return (
    <>
      <PageHeader title="Members" description={data ? `${data.members.length} people in ${ctx.org.name}` : undefined} />
      {!data ? (
        <Loading error={error} />
      ) : (
      <PageBody>
        <Members
          slug={slug}
          me={data.me}
          members={data.members}
          roleNames={data.roles.map((r) => r.name)}
          can={{ add: ctx.can("member", "create"), update: ctx.can("member", "update"), remove: ctx.can("member", "delete") }}
        />
      </PageBody>
      )}
    </>
  );
}

/** me is my member id in this organization (empty for a super admin who isn't a member) */
function Members({ slug, me, members, roleNames, can }: { slug: string; me: string; members: M[]; roleNames: string[]; can: { add: boolean; update: boolean; remove: boolean } }) {
  const { run, pending } = useAction();
  const [adding, setAdding] = useState(false);
  // the password goes away to close the dialog; the email stays so the closing dialog doesn't read "undefined"
  const [secret, setSecret] = useState<string | null>(null);
  const [who, setWho] = useState("");
  return (
    <>
      {can.add && (
        <div className="mb-4 flex justify-end">
          <Button onClick={() => setAdding(true)}>
            <UserPlus /> Add member
          </Button>
        </div>
      )}
      <ul className="divide-y rounded-lg border bg-card">
        {members.map((m) => (
          <li key={m.id} className="flex flex-wrap items-center gap-x-4 gap-y-2 px-4 py-3">
            <Avatar className="size-9">
              <AvatarFallback>{m.name.slice(0, 2).toUpperCase()}</AvatarFallback>
            </Avatar>
            <div className="min-w-0 flex-1">
              <p className="font-medium">
                {m.name} {!!me && m.id === me && <span className="text-muted-foreground">(you)</span>}
                {m.banned && <Badge variant="destructive" className="ml-2">suspended</Badge>}
              </p>
              <p className="truncate text-sm text-muted-foreground">{m.email} · joined {ago(m.createdAt)}</p>
            </div>
            <RolePicker
              value={m.role.split(",")}
              options={roleNames}
              disabled={!can.update || pending}
              onChange={(r) => run(() => call("PUT", `/o/${slug}/members/${m.id}`, { roles: r }), "Roles updated")}
            />
            {can.remove && m.id !== me && (
              <ConfirmButton
                title={`Remove ${m.name}?`}
                description="They lose access to this organization at once. Their account stays, and an admin can add them again."
                confirm="Remove member"
                onConfirm={() => run(() => call("DELETE", `/o/${slug}/members/${m.id}`), "Member removed")}
              >
                <Trash2 /> <span className="sr-only">Remove</span>
              </ConfirmButton>
            )}
          </li>
        ))}
      </ul>
      <AddDialog
        open={adding}
        onClose={() => setAdding(false)}
        roleNames={roleNames}
        onAdd={(email, name, roles) =>
          run(() => call<{ generatedPassword: string | null }>("POST", `/o/${slug}/members`, { email, name, roles }), "Member added", (r) => {
            setAdding(false);
            if (r.generatedPassword) {
              setWho(email);
              setSecret(r.generatedPassword);
            }
          })
        }
        pending={pending}
      />
      <SecretOnce
        secret={secret}
        title="Account created"
        description={`${who} had no account, so one was made. Give them this password; it is shown only now. They can change it under Profile.`}
        onClose={() => setSecret(null)}
      />
    </>
  );
}

function RolePicker({ value, options, onChange, disabled }: { value: string[]; options: string[]; onChange: (r: string[]) => void; disabled: boolean }) {
  const [sel, setSel] = useState(value);
  return (
    <Popover
      onOpenChange={(o) => {
        if (o) setSel(value); // start from the saved roles
        else if (sel.join() !== value.join() && sel.length) onChange(sel);
      }}
    >
      <PopoverTrigger
        disabled={disabled}
        render={
          <Button variant="outline" size="sm" className="max-w-56 justify-start">
            <span className="truncate">{value.join(", ")}</span>
          </Button>
        }
      />
      <PopoverContent className="w-72" align="end">
        <p className="mb-2 text-sm font-medium">Roles</p>
        <div className="space-y-2">
          {options.map((r) => (
            <label key={r} className="flex items-start gap-2.5 text-sm">
              <Checkbox
                checked={sel.includes(r)}
                onCheckedChange={(c) => setSel(c ? [...sel, r] : sel.filter((x) => x !== r))}
                className="mt-0.5"
              />
              <span>
                {r}
                <span className="block text-xs text-muted-foreground">{roleHelp[r] ?? "custom role"}</span>
              </span>
            </label>
          ))}
        </div>
        <p className="mt-3 text-xs text-muted-foreground">Changes save when you close this. A member gets every permission of every role they have.</p>
      </PopoverContent>
    </Popover>
  );
}

function AddDialog({ open, onClose, roleNames, onAdd, pending }: { open: boolean; onClose: () => void; roleNames: string[]; onAdd: (email: string, name: string, roles: string[]) => void; pending: boolean }) {
  const [roles, setRoles] = useState(["member"]);
  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <form
          className="space-y-4"
          onSubmit={(e) => {
            e.preventDefault();
            const f = new FormData(e.currentTarget);
            onAdd(String(f.get("email")), String(f.get("name") ?? ""), roles);
          }}
        >
          <DialogHeader>
            <DialogTitle>Add a member</DialogTitle>
            <DialogDescription>If there is no account for this email yet, one is created and you get a one-time password to hand over.</DialogDescription>
          </DialogHeader>
          <div className="space-y-1.5">
            <Label htmlFor="m-email">Email</Label>
            <Input id="m-email" name="email" type="email" required autoFocus />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="m-name">Name (for a new account)</Label>
            <Input id="m-name" name="name" />
          </div>
          <fieldset className="space-y-2">
            <legend className="mb-1.5 text-sm font-medium">Roles</legend>
            {roleNames.map((r) => (
              <label key={r} className="flex items-start gap-2.5 text-sm">
                <Checkbox checked={roles.includes(r)} onCheckedChange={(c) => setRoles(c ? [...roles, r] : roles.filter((x) => x !== r))} className="mt-0.5" />
                <span>
                  {r} <span className="text-muted-foreground">— {roleHelp[r] ?? "custom role"}</span>
                </span>
              </label>
            ))}
          </fieldset>
          <DialogFooter>
            <Button type="submit" disabled={pending || !roles.length}>Add member</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
