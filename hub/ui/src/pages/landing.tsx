import { useEffect, useState } from "react";
import { Link } from "@/lib/next";
import { Logo } from "@/components/logo";
import { Button } from "@/components/ui/button";

const QUERY: [string, string][] = [
  ['from logs{service="api"}', "one stream of 200: the rest are skipped"],
  ["| last 1h", "parts outside the hour are never opened"],
  ['| search "timeout"', "a bloom filter per block rules out the rest"],
  ["| where status >= 500", "min/max per block, then per row"],
  ["| stats count() by path", "count per group"],
];

const FEATURES: [string, string][] = [
  ["Console", "A SQL IDE (schema browser, autocompletion, transactions, explain plans) and a psql-style terminal for every connection you're allowed to use. Sessions are read-only unless the connection and your role both allow writes. Stream the WAL or mirror tables with oredb."],
  ["Logs", "Send JSON lines with an ingest key. Search by labels, fields and words over columnar parts with per-block bloom filters, and set how long to keep them."],
  ["Ore IDE", "Completion and hover from the standard library, errors as you type, the generated assembly beside your code, and sandboxed runs on macOS or in QEMU."],
];


/** One line of Ore followed down to the serial port. The loop is silent and autoplays; the long cut has controls. */
function Dive() {
  const [full, setFull] = useState(false);
  const still = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
  return (
    <section className="mx-auto max-w-6xl px-6 pb-20">
      <div className="overflow-hidden rounded-xl bg-code shadow-[0_30px_60px_-30px_rgba(20,40,34,0.45)]">
        {full ? (
          <video key="full" className="aspect-video w-full" src="/video/ore-dive.mp4" poster="/video/ore-poster.jpg" controls autoPlay playsInline />
        ) : (
          <video key="loop" className="aspect-video w-full" poster="/video/ore-poster.jpg" autoPlay={!still} controls={still} muted loop playsInline preload="metadata">
            <source src="/video/ore-loop.webm" type="video/webm" />
            <source src="/video/ore-loop.mp4" type="video/mp4" />
          </video>
        )}
      </div>
      <div className="mt-3 flex flex-wrap items-center justify-between gap-x-6 gap-y-1 text-sm text-muted-foreground">
        <span>One line of Ore, followed down to the instruction, the byte and the character on the serial line. Every frame is real compiler, objdump and QEMU output.</span>
        <button type="button" onClick={() => setFull(!full)} className="underline underline-offset-4 hover:text-foreground">
          {full ? "Back to the loop" : "Watch the 30 s version"}
        </button>
      </div>
    </section>
  );
}

/** signed in? a plain fetch, so a 401 doesn't redirect to /login like api() does */
function useSignedIn() {
  const [signedIn, setSignedIn] = useState(false);
  useEffect(() => {
    let live = true;
    fetch("/api/me", { credentials: "same-origin" }).then(
      (r) => live && setSignedIn(r.ok),
      () => {},
    );
    return () => void (live = false);
  }, []);
  return signedIn;
}

export default function Page() {
  const signedIn = useSignedIn();
  useEffect(() => void (document.title = "Ore Hub"), []);
  const cta = signedIn ? "Open Ore Hub" : "Sign in";
  const ctaHref = signedIn ? "/app" : "/login";
  return (
    <main className="min-h-svh">
      <header className="mx-auto flex max-w-6xl items-center justify-between px-6 py-5">
        <Logo />
        <nav className="flex items-center gap-1">
          <Button variant="ghost" render={<Link href="/docs" />}>
            Docs
          </Button>
          <Button render={<Link href={ctaHref} />}>{cta}</Button>
        </nav>
      </header>

      <section className="mx-auto grid max-w-6xl items-center gap-12 px-6 pt-12 pb-20 lg:grid-cols-[1fr_1.3fr]">
        <div>
          <h1 className="text-4xl leading-[1.1] font-semibold sm:text-5xl">Your team&apos;s PostgreSQL, logs and Ore code in one place.</h1>
          <p className="mt-5 max-w-lg text-lg text-muted-foreground">
            Give people a console on a database without giving them its password. Search your logs and see how much data each search skipped. Write Ore and read the
            instructions it becomes.
          </p>
          <div className="mt-8 flex gap-2">
            <Button size="lg" render={<Link href={ctaHref} />}>
              {cta}
            </Button>
            <Button size="lg" variant="outline" render={<Link href="/docs" />}>
              Read the docs
            </Button>
          </div>
        </div>
        <figure className="overflow-hidden rounded-xl bg-code font-mono text-[13px] [font-variant-ligatures:none] text-code-foreground shadow-[0_30px_60px_-30px_rgba(20,40,34,0.45)]">
          <figcaption className="flex items-center justify-between border-b border-white/10 px-5 py-2.5 text-xs text-white/50">
            <span>oredb assay explain</span>
            <span>Assay, the log query language</span>
          </figcaption>
          {QUERY.map(([q, note], i) => (
            <div
              key={i}
              className="grid grid-cols-[auto_1fr] gap-6 border-b border-white/5 px-5 py-3.5 last:border-0"
              style={{ background: `color-mix(in oklab, var(--primary) ${3 + i * 5}%, transparent)` }}
            >
              <span className="whitespace-nowrap">{q}</span>
              <span className="hidden text-right text-xs leading-5 text-white/45 sm:block">-- {note}</span>
            </div>
          ))}
        </figure>
      </section>

      <Dive />

      <section className="border-t bg-card">
        <div className="mx-auto grid max-w-6xl gap-x-12 gap-y-10 px-6 py-16 md:grid-cols-3">
          {FEATURES.map(([t, d]) => (
            <div key={t}>
              <h2 className="font-semibold">{t}</h2>
              <p className="mt-2 text-sm leading-relaxed text-muted-foreground">{d}</p>
            </div>
          ))}
        </div>
      </section>

      <section className="mx-auto max-w-6xl px-6 py-16">
        <h2 className="text-2xl font-semibold">Who can do what</h2>
        <p className="mt-2 max-w-2xl text-muted-foreground">
          A super admin creates accounts and organizations and names each organization&apos;s admin. Admins add their team and hand out roles, built in or made from
          exactly the permissions they tick. Every query, stream, search and run is recorded.
        </p>
      </section>

      <footer className="border-t">
        <div className="mx-auto flex max-w-6xl justify-between px-6 py-6 text-sm text-muted-foreground">
          <span>Ore, oredb and Ore Hub are MIT or Apache-2.0.</span>
          <a href="https://github.com/EV-OD/ore" className="hover:text-foreground">
            Source on GitHub
          </a>
        </div>
      </footer>
    </main>
  );
}
