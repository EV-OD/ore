import { useEffect, useState } from "react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Checkbox } from "@/components/ui/checkbox";
import { PageBody, PageHeader } from "@/components/app/page-header";
import { call } from "@/lib/api";
import { refresh } from "@/lib/data";
import { useMe } from "@/lib/session";

export default function ProfilePage() {
  useEffect(() => {
    document.title = "Profile · Ore Hub";
  }, []);
  return (
    <>
      <PageHeader title="Profile and security" />
      <PageBody>
        <Profile />
      </PageBody>
    </>
  );
}

function Profile() {
  const { user } = useMe();
  const [name, setName] = useState(user.name);
  const [revokeOthers, setRevokeOthers] = useState(true);
  const [pending, setPending] = useState(false);
  return (
    <div className="grid max-w-4xl gap-12 lg:grid-cols-2">
      <section className="space-y-4">
        <h2 className="text-lg font-semibold">Profile</h2>
        <form
          className="space-y-3"
          onSubmit={async (e) => {
            e.preventDefault();
            setPending(true);
            const r = await call("PATCH", "/me", { name });
            setPending(false);
            if (!r.ok) toast.error(r.error);
            else {
              toast.success("Name saved");
              refresh();
            }
          }}
        >
          <div className="space-y-1.5">
            <Label htmlFor="p-name">Name</Label>
            <Input id="p-name" value={name} onChange={(e) => setName(e.target.value)} required />
          </div>
          <div className="space-y-1.5">
            <Label>Email</Label>
            <p className="text-sm">{user.email}</p>
            <p className="text-xs text-muted-foreground">A super admin can change your email.</p>
          </div>
          <Button type="submit" disabled={pending || name === user.name}>Save name</Button>
        </form>
      </section>

      <section className="space-y-4">
        <h2 className="text-lg font-semibold">Password</h2>
        <form
          className="space-y-3"
          onSubmit={async (e) => {
            e.preventDefault();
            const form = e.currentTarget;
            const f = new FormData(form);
            const next = String(f.get("new"));
            if (next !== String(f.get("again"))) return void toast.error("The new passwords don't match.");
            setPending(true);
            const r = await call("POST", "/me/password", { current: String(f.get("current")), new: next, revokeOthers });
            setPending(false);
            if (!r.ok) toast.error(r.error);
            else {
              toast.success("Password changed");
              form.reset();
            }
          }}
        >
          <div className="space-y-1.5"><Label htmlFor="pw-cur">Current password</Label><Input id="pw-cur" name="current" type="password" autoComplete="current-password" required /></div>
          <div className="space-y-1.5"><Label htmlFor="pw-new">New password</Label><Input id="pw-new" name="new" type="password" autoComplete="new-password" minLength={8} required /></div>
          <div className="space-y-1.5"><Label htmlFor="pw-again">New password again</Label><Input id="pw-again" name="again" type="password" autoComplete="new-password" minLength={8} required /></div>
          <label className="flex items-center gap-2 text-sm">
            <Checkbox checked={revokeOthers} onCheckedChange={(c) => setRevokeOthers(!!c)} /> Sign out my other devices
          </label>
          <Button type="submit" disabled={pending}>Change password</Button>
        </form>
      </section>
    </div>
  );
}
