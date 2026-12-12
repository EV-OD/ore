import { useEffect, useState } from "react";
import { api } from "@/lib/api";
import { Logo } from "@/components/logo";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";

/** First run only: the first account becomes the super admin. */
export default function SetupPage() {
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  useEffect(() => {
    document.title = "Set up · Ore Hub";
    api<{ needsSetup: boolean }>("GET", "/setup").then((s) => !s.needsSetup && location.replace("/login"), () => {});
  }, []);
  return (
    <main className="mx-auto flex min-h-svh max-w-md flex-col justify-center p-8">
      <Logo />
      <h1 className="mt-10 text-2xl font-semibold">Create the super admin</h1>
      <p className="mt-2 text-sm text-muted-foreground">
        This account manages every user and organization on this Ore Hub. This page only works once, while there are no accounts.
      </p>
      <form
        className="mt-8 space-y-4"
        onSubmit={async (e) => {
          e.preventDefault();
          const f = new FormData(e.currentTarget);
          setPending(true);
          setError(null);
          try {
            await api("POST", "/setup", { name: f.get("name"), email: f.get("email"), password: f.get("password") });
            location.replace("/app");
          } catch (err) {
            setError((err as Error).message);
            setPending(false);
          }
        }}
      >
        <div className="space-y-1.5">
          <Label htmlFor="name">Name</Label>
          <Input id="name" name="name" required autoFocus />
        </div>
        <div className="space-y-1.5">
          <Label htmlFor="email">Email</Label>
          <Input id="email" name="email" type="email" required />
        </div>
        <div className="space-y-1.5">
          <Label htmlFor="password">Password</Label>
          <Input id="password" name="password" type="password" minLength={8} required />
          <p className="text-xs text-muted-foreground">At least 8 characters.</p>
        </div>
        {error && <p className="text-sm text-destructive">{error}</p>}
        <Button type="submit" className="h-9 w-full" disabled={pending}>{pending ? "Creating…" : "Create super admin"}</Button>
      </form>
    </main>
  );
}
