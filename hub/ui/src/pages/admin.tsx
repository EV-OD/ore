import { useEffect, useState } from "react";
import { MoreHorizontal, Plus, UserPlus } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Loading, SecretOnce, selectClass, useAction } from "@/components/app/kit";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { call } from "@/lib/api";
import { useData } from "@/lib/data";
import { Link, useSearchParams } from "@/lib/next";
import { useMe } from "@/lib/session";
import { ago } from "@/lib/format";

type U = { id: string; name: string; email: string; role: string; banned: boolean; banReason: string | null; createdAt: number };
type O = { id: string; name: string; slug: string; members: number; createdAt: number };

export default function AdminPage() {
  const me = useMe();
  const sp = useSearchParams();
  const { data, error } = useData<{ users: U[]; orgs: O[] }>(me.user.superadmin ? "/admin" : null);
  useEffect(() => {
    document.title = "Users & organizations · Ore Hub";
  }, []);
  return (
    <>
      <PageHeader title="Users & organizations" description="Super admin: every account and organization on this Ore Hub." />
      <PageBody>
        {!me.user.superadmin ? (
          <p className="text-sm text-muted-foreground">You don&apos;t have access to this page. Only a super admin can manage users and organizations.</p>
        ) : !data ? (
          <Loading error={error} />
        ) : (
          <Admin
            me={me.user.id}
            tab={sp.get("tab") === "orgs" ? "orgs" : "users"}
            openNewOrg={sp.get("new") === "1"}
            users={data.users.map((u) => ({ ...u, role: u.role ?? "user", banned: !!u.banned }))}
            orgs={data.orgs}
          />
        )}
      </PageBody>
    </>
  );
}

function Admin({ me, tab, openNewOrg, users, orgs }: { me: string; tab: "users" | "orgs"; openNewOrg: boolean; users: U[]; orgs: O[] }) {
  const { run, pending } = useAction();
  const [current, setCurrent] = useState<string>(tab);
  const [newUser, setNewUser] = useState(false);
  const [newOrg, setNewOrg] = useState(openNewOrg);
  // the password goes away to close the dialog; who it is for stays until the next one so the closing dialog doesn't read "For undefined"
  const [secret, setSecret] = useState<string | null>(null);
  const [who, setWho] = useState("");
  const [filter, setFilter] = useState("");
  // following a link to ?tab=orgs&new=1 while already here
  useEffect(() => setCurrent(tab), [tab]);
  useEffect(() => {
    if (openNewOrg) setNewOrg(true);
  }, [openNewOrg]);
  const showSecret = (email: string, pw: string) => {
    setWho(email);
    setSecret(pw);
  };
  const shown = users.filter((u) => `${u.name} ${u.email}`.toLowerCase().includes(filter.toLowerCase()));
  return (
    <Tabs value={current} onValueChange={(v) => setCurrent(String(v))}>
      <div className="mb-4 flex flex-wrap items-center gap-3">
        <TabsList>
          <TabsTrigger value="users">Users ({users.length})</TabsTrigger>
          <TabsTrigger value="orgs">Organizations ({orgs.length})</TabsTrigger>
        </TabsList>
        <div className="ml-auto flex gap-2">
          <Button variant="outline" onClick={() => setNewUser(true)}>
            <UserPlus /> New user
          </Button>
          <Button onClick={() => setNewOrg(true)}>
            <Plus /> New organization
          </Button>
        </div>
      </div>
      <TabsContent value="users">
        <Input placeholder="Filter by name or email" value={filter} onChange={(e) => setFilter(e.target.value)} className="mb-3 max-w-xs" />
        <ul className="divide-y rounded-lg border bg-card">
          {shown.map((u) => (
            <li key={u.id} className="flex flex-wrap items-center gap-x-4 gap-y-1 px-4 py-3">
              <div className="min-w-0 flex-1">
                <p className="font-medium">
                  {u.name} {u.id === me && <span className="text-muted-foreground">(you)</span>}
                </p>
                <p className="truncate text-sm text-muted-foreground">{u.email} · since {ago(u.createdAt)}</p>
              </div>
              {u.role === "superadmin" && <Badge>super admin</Badge>}
              {u.banned && <Badge variant="destructive">suspended</Badge>}
              <DropdownMenu>
                <DropdownMenuTrigger render={<Button variant="ghost" size="icon-sm" aria-label={`Actions for ${u.name}`} disabled={pending} />}>
                  <MoreHorizontal />
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" className="min-w-52">
                  <DropdownMenuItem
                    onClick={() =>
                      run(
                        () => call<{ generatedPassword: string }>("POST", `/admin/users/${u.id}/reset-password`),
                        undefined,
                        (r) => showSecret(u.email, r.generatedPassword),
                      )
                    }
                  >
                    Reset password
                  </DropdownMenuItem>
                  {u.id !== me && (
                    <>
                      <DropdownMenuItem onClick={() => run(() => call("PATCH", `/admin/users/${u.id}`, { superadmin: u.role !== "superadmin" }), "Role changed")}>
                        {u.role === "superadmin" ? "Remove super admin" : "Make super admin"}
                      </DropdownMenuItem>
                      <DropdownMenuItem
                        onClick={() => run(() => call("PATCH", `/admin/users/${u.id}`, { banned: !u.banned }), u.banned ? "Account restored" : "Account suspended")}
                      >
                        {u.banned ? "Restore account" : "Suspend account"}
                      </DropdownMenuItem>
                      <DropdownMenuSeparator />
                      <DropdownMenuItem
                        variant="destructive"
                        onClick={() =>
                          confirm(`Delete ${u.email}? Their memberships go too. This can't be undone.`) &&
                          run(() => call("DELETE", `/admin/users/${u.id}`), "User deleted")
                        }
                      >
                        Delete user
                      </DropdownMenuItem>
                    </>
                  )}
                </DropdownMenuContent>
              </DropdownMenu>
            </li>
          ))}
        </ul>
      </TabsContent>
      <TabsContent value="orgs">
        {orgs.length === 0 ? (
          <p className="rounded-lg border border-dashed p-10 text-center text-sm text-muted-foreground">No organizations yet. Create one and choose its admin.</p>
        ) : (
          <ul className="divide-y rounded-lg border bg-card">
            {orgs.map((o) => (
              <li key={o.id} className="flex items-center gap-4 px-4 py-3">
                <div className="flex-1">
                  <Link href={`/app/o/${o.slug}`} className="font-medium hover:underline">{o.name}</Link>
                  <p className="text-sm text-muted-foreground">/{o.slug} · {o.members} member{o.members === 1 ? "" : "s"} · created {ago(o.createdAt)}</p>
                </div>
                <Button variant="outline" size="sm" render={<Link href={`/app/o/${o.slug}/members`} />}>Members</Button>
              </li>
            ))}
          </ul>
        )}
      </TabsContent>

      <UserDialog
        open={newUser}
        onClose={() => setNewUser(false)}
        pending={pending}
        onCreate={(v) =>
          run(() => call<{ generatedPassword: string | null }>("POST", "/admin/users", v), "User created", (r) => {
            setNewUser(false);
            if (r.generatedPassword) showSecret(v.email, r.generatedPassword);
          })
        }
      />
      <OrgDialog
        open={newOrg}
        onClose={() => setNewOrg(false)}
        users={users.filter((u) => !u.banned)}
        pending={pending}
        onCreate={(v) => run(() => call<{ slug: string }>("POST", "/admin/orgs", v), "Organization created", () => setNewOrg(false))}
      />
      <SecretOnce
        secret={secret}
        title="New password"
        description={`For ${who}. It is shown only now; hand it over privately. They can change it under Profile.`}
        onClose={() => setSecret(null)}
      />
    </Tabs>
  );
}

function UserDialog({ open, onClose, onCreate, pending }: { open: boolean; onClose: () => void; pending: boolean; onCreate: (v: { name: string; email: string; password: string; superadmin: boolean }) => void }) {
  const [sa, setSa] = useState(false);
  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <form
          className="space-y-4"
          onSubmit={(e) => {
            e.preventDefault();
            const f = new FormData(e.currentTarget);
            onCreate({ name: String(f.get("name")), email: String(f.get("email")), password: String(f.get("password") ?? ""), superadmin: sa });
          }}
        >
          <DialogHeader>
            <DialogTitle>New user</DialogTitle>
            <DialogDescription>Leave the password empty to generate one. Add the user to organizations from there.</DialogDescription>
          </DialogHeader>
          <div className="space-y-1.5"><Label htmlFor="u-name">Name</Label><Input id="u-name" name="name" required autoFocus /></div>
          <div className="space-y-1.5"><Label htmlFor="u-email">Email</Label><Input id="u-email" name="email" type="email" required /></div>
          <div className="space-y-1.5"><Label htmlFor="u-pw">Password (optional)</Label><Input id="u-pw" name="password" type="password" minLength={8} autoComplete="new-password" /></div>
          <label className="flex items-start gap-2.5 text-sm">
            <Checkbox checked={sa} onCheckedChange={(c) => setSa(!!c)} className="mt-0.5" />
            <span>Super admin <span className="block text-xs text-muted-foreground">Can manage every user and organization.</span></span>
          </label>
          <DialogFooter><Button type="submit" disabled={pending}>Create user</Button></DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function OrgDialog({ open, onClose, users, onCreate, pending }: { open: boolean; onClose: () => void; users: U[]; pending: boolean; onCreate: (v: { name: string; slug: string; adminUserId: string }) => void }) {
  const [name, setName] = useState("");
  const [slug, setSlug] = useState("");
  const auto = name.toLowerCase().trim().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "");
  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <form
          className="space-y-4"
          onSubmit={(e) => {
            e.preventDefault();
            const f = new FormData(e.currentTarget);
            onCreate({ name, slug: slug || auto, adminUserId: String(f.get("admin")) });
          }}
        >
          <DialogHeader>
            <DialogTitle>New organization</DialogTitle>
            <DialogDescription>The person you choose becomes its admin and can add the rest of the team. Create their account first if needed.</DialogDescription>
          </DialogHeader>
          <div className="space-y-1.5"><Label htmlFor="o-name">Name</Label><Input id="o-name" value={name} onChange={(e) => setName(e.target.value)} required autoFocus /></div>
          <div className="space-y-1.5">
            <Label htmlFor="o-slug">Address</Label>
            <div className="flex items-center gap-1 text-sm text-muted-foreground">
              /app/o/<Input id="o-slug" value={slug} placeholder={auto || "acme"} onChange={(e) => setSlug(e.target.value)} className="font-mono" />
            </div>
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="o-admin">Admin</Label>
            <select id="o-admin" name="admin" className={selectClass} required defaultValue="">
              <option value="" disabled>Choose a person</option>
              {users.map((u) => <option key={u.id} value={u.id}>{u.name} ({u.email})</option>)}
            </select>
          </div>
          <DialogFooter><Button type="submit" disabled={pending}>Create organization</Button></DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
