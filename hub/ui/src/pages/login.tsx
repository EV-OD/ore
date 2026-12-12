import { useEffect, useState } from "react";
import { Link, useSearchParams } from "@/lib/next";
import { api } from "@/lib/api";
import { Logo } from "@/components/logo";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";

export default function LoginPage() {
  const sp = useSearchParams();
  const n = sp.get("next") ?? "";
  const next = n.startsWith("/app") ? n : "/app";
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  useEffect(() => {
    document.title = "Sign in · Ore Hub";
    // first run: no accounts yet; already signed in: straight in
    api<{ needsSetup: boolean }>("GET", "/setup").then((s) => s.needsSetup && location.replace("/setup"), () => {});
    fetch("/api/me").then((r) => r.ok && location.replace(next), () => {});
  }, [next]);
  return (
    <main className="grid min-h-svh lg:grid-cols-[1fr_1.1fr]">
      <section className="flex flex-col justify-between p-8 sm:p-12">
        <Link href="/" className="w-fit">
          <Logo />
        </Link>
        <div className="mx-auto w-full max-w-sm py-12">
          <h1 className="text-2xl font-semibold">Sign in</h1>
          <p className="mt-1 text-sm text-muted-foreground">Your administrator creates accounts. Ask them if you don&apos;t have one yet.</p>
          <form
            className="mt-8 space-y-4"
            onSubmit={async (e) => {
              e.preventDefault();
              const f = new FormData(e.currentTarget);
              setPending(true);
              setError(null);
              try {
                await api("POST", "/login", { email: String(f.get("email")), password: String(f.get("password")) });
                location.replace(next);
              } catch (err) {
                setError((err as Error).message);
                setPending(false);
              }
            }}
          >
            <div className="space-y-1.5">
              <Label htmlFor="email">Email</Label>
              <Input id="email" name="email" type="email" autoComplete="email" required autoFocus />
            </div>
            <div className="space-y-1.5">
              <Label htmlFor="password">Password</Label>
              <Input id="password" name="password" type="password" autoComplete="current-password" required />
            </div>
            {error && <p className="text-sm text-destructive" role="alert">{error}</p>}
            <Button type="submit" className="h-9 w-full" disabled={pending}>
              {pending ? "Signing in…" : "Sign in"}
            </Button>
          </form>
        </div>
        <p className="text-xs text-muted-foreground">
          <Link href="/docs" className="underline-offset-4 hover:underline">Documentation</Link>
        </p>
      </section>
      <aside className="relative hidden overflow-hidden bg-code text-code-foreground lg:block">
        <Strata />
      </aside>
    </main>
  );
}

/** Rock strata drawn from an Assay query and its plan. */
function Strata() {
  const lines: [string, string][] = [
    ['from logs{service="api"}', "streams: 1 label match"],
    ["| last 1h", "parts outside the hour are skipped"],
    ['| search "timeout"', "token bloom filter per block"],
    ["| where status >= 500", "min/max per block"],
    ["| stats count() by path", "count"],
    ["| sort count desc", ""],
  ];
  return (
    <div className="absolute inset-0 flex flex-col justify-end">
      <div className="font-mono text-[13px] [font-variant-ligatures:none]">
        {lines.map(([q, note], i) => (
          <div
            key={i}
            className="flex items-baseline justify-between gap-6 border-t border-white/5 px-10 py-5"
            style={{ background: `color-mix(in oklab, var(--primary) ${4 + i * 5}%, transparent)` }}
          >
            <span>{q}</span>
            <span className="text-right text-white/45">{note && `-- ${note}`}</span>
          </div>
        ))}
      </div>
    </div>
  );
}
