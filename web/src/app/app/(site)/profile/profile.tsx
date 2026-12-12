"use client";
import { useEffect, useState } from "react";
import { useRouter } from "next/navigation";
import { toast } from "sonner";
import { Monitor } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Checkbox } from "@/components/ui/checkbox";
import { authClient } from "@/lib/auth-client";
import { ago } from "@/lib/format";

type S = { id: string; token: string; userAgent?: string | null; ipAddress?: string | null; createdAt: Date | string; updatedAt: Date | string };

function device(ua?: string | null) {
  if (!ua) return "Unknown device";
  const b = /Edg\//.test(ua) ? "Edge" : /Chrome\//.test(ua) ? "Chrome" : /Firefox\//.test(ua) ? "Firefox" : /Safari\//.test(ua) ? "Safari" : /curl|node|undici/i.test(ua) ? "Script" : "Browser";
  const os = /Mac OS X/.test(ua) ? "macOS" : /Windows/.test(ua) ? "Windows" : /Android/.test(ua) ? "Android" : /iPhone|iPad/.test(ua) ? "iOS" : /Linux/.test(ua) ? "Linux" : "";
  return os ? `${b} on ${os}` : b;
}

export function Profile({ user, currentSession }: { user: { name: string; email: string; image: string; createdAt: string }; currentSession: string }) {
  const router = useRouter();
  const [name, setName] = useState(user.name);
  const [sessions, setSessions] = useState<S[] | null>(null);
  const [revokeOthers, setRevokeOthers] = useState(true);
  const load = () => authClient.listSessions().then((r) => setSessions((r.data as S[]) ?? []));
  useEffect(() => {
    void load();
  }, []);
  return (
    <div className="grid max-w-4xl gap-12 lg:grid-cols-2">
      <section className="space-y-4">
        <h2 className="text-lg font-semibold">Profile</h2>
        <form
          className="space-y-3"
          onSubmit={async (e) => {
            e.preventDefault();
            const { error } = await authClient.updateUser({ name });
            if (error) toast.error(error.message);
            else {
              toast.success("Name saved");
              router.refresh();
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
          <Button type="submit" disabled={name === user.name}>Save name</Button>
        </form>
      </section>

      <section className="space-y-4">
        <h2 className="text-lg font-semibold">Password</h2>
        <form
          className="space-y-3"
          onSubmit={async (e) => {
            e.preventDefault();
            const f = new FormData(e.currentTarget);
            const next = String(f.get("new"));
            if (next !== String(f.get("again"))) return toast.error("The new passwords don't match.");
            const { error } = await authClient.changePassword({ currentPassword: String(f.get("current")), newPassword: next, revokeOtherSessions: revokeOthers });
            if (error) toast.error(error.message);
            else {
              toast.success("Password changed");
              e.currentTarget.reset();
              void load();
            }
          }}
        >
          <div className="space-y-1.5"><Label htmlFor="pw-cur">Current password</Label><Input id="pw-cur" name="current" type="password" autoComplete="current-password" required /></div>
          <div className="space-y-1.5"><Label htmlFor="pw-new">New password</Label><Input id="pw-new" name="new" type="password" autoComplete="new-password" minLength={8} required /></div>
          <div className="space-y-1.5"><Label htmlFor="pw-again">New password again</Label><Input id="pw-again" name="again" type="password" autoComplete="new-password" minLength={8} required /></div>
          <label className="flex items-center gap-2 text-sm">
            <Checkbox checked={revokeOthers} onCheckedChange={(c) => setRevokeOthers(!!c)} /> Sign out my other devices
          </label>
          <Button type="submit">Change password</Button>
        </form>
      </section>

      <section className="space-y-4 lg:col-span-2">
        <div className="flex items-end justify-between">
          <h2 className="text-lg font-semibold">Where you&apos;re signed in</h2>
          {sessions && sessions.length > 1 && (
            <Button
              variant="outline"
              size="sm"
              onClick={async () => {
                await authClient.revokeOtherSessions();
                toast.success("Signed out everywhere else");
                void load();
              }}
            >
              Sign out other devices
            </Button>
          )}
        </div>
        <ul className="divide-y rounded-lg border bg-card">
          {sessions?.map((s) => (
            <li key={s.id} className="flex items-center gap-3 px-4 py-3 text-sm">
              <Monitor className="size-4 text-muted-foreground" />
              <span className="flex-1">
                {device(s.userAgent)}
                {s.id === currentSession && <span className="ml-2 text-primary">this device</span>}
                <span className="block text-xs text-muted-foreground">
                  {s.ipAddress ? `${s.ipAddress} · ` : ""}signed in {ago(s.createdAt)}, active {ago(s.updatedAt)}
                </span>
              </span>
              {s.id !== currentSession && (
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={async () => {
                    await authClient.revokeSession({ token: s.token });
                    void load();
                  }}
                >
                  Sign out
                </Button>
              )}
            </li>
          ))}
          {!sessions && <li className="px-4 py-3 text-sm text-muted-foreground">Loading…</li>}
        </ul>
      </section>
    </div>
  );
}
