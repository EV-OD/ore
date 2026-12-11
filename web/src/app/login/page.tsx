import Link from "next/link";
import { redirect } from "next/navigation";
import { connection } from "next/server";
import { Logo } from "@/components/logo";
import { getSession } from "@/server/session";
import { needsSetup } from "@/server/actions/setup";
import { LoginForm } from "./login-form";

export const metadata = { title: "Sign in" };

export default async function LoginPage(props: PageProps<"/login">) {
  await connection();
  if (await needsSetup()) redirect("/setup");
  if (await getSession()) redirect("/app");
  const sp = await props.searchParams;
  const next = typeof sp.next === "string" && sp.next.startsWith("/app") ? sp.next : "/app";
  return (
    <main className="grid min-h-svh lg:grid-cols-[1fr_1.1fr]">
      <section className="flex flex-col justify-between p-8 sm:p-12">
        <Link href="/" className="w-fit">
          <Logo />
        </Link>
        <div className="mx-auto w-full max-w-sm py-12">
          <h1 className="text-2xl font-semibold">Sign in</h1>
          <p className="mt-1 text-sm text-muted-foreground">Your administrator creates accounts. Ask them if you don&apos;t have one yet.</p>
          {sp.setup && <p className="mt-4 rounded-md bg-accent px-3 py-2 text-sm text-accent-foreground">Super admin account created. Sign in with it.</p>}
          {sp.banned && <p className="mt-4 rounded-md bg-destructive/10 px-3 py-2 text-sm text-destructive">This account is suspended.</p>}
          <LoginForm next={next} />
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
    ["from logs{service=\"api\"}", "streams: 1 label match"],
    ["| last 1h", "parts outside the hour are skipped"],
    ["| search \"timeout\"", "token bloom filter per block"],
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
