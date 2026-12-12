import { useState } from "react";
import { KeyRound, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { ConfirmButton, CopyButton, SecretOnce, useAction } from "@/components/app/kit";
import { call } from "@/lib/api";
import { ago, bytes, nsTime, num } from "@/lib/format";

export type Key = { id: string; name: string; prefix: string; createdAt: number; lastUsedAt: number | null; createdByName?: string | null };
export type Stats = { parts: number; rows_in_parts: number; memtable_rows: number; streams: number; part_bytes: number; bloom_bytes: number; min_time: number | null; max_time: number | null } | null;

export function LogSettings({ slug, origin, keys, retentionDays, stats, can }: { slug: string; origin: string; keys: Key[]; retentionDays: number | null; stats: Stats; can: { ingest: boolean; manage: boolean } }) {
  const { run, pending } = useAction();
  const [secret, setSecret] = useState<string | null>(null);
  const [days, setDays] = useState(retentionDays ? String(retentionDays) : "");
  const curl = `curl -X POST ${origin}/api/ingest \\
  -H "Authorization: Bearer $ORE_HUB_KEY" \\
  -H "Content-Type: application/x-ndjson" \\
  --data-binary @- <<'EOF'
{"time":"${new Date().toISOString().slice(0, 19)}Z","labels":{"service":"api","env":"prod"},"msg":"GET /orders 500 upstream timeout","status":500,"took_ms":1830}
EOF`;
  return (
    <div className="grid gap-12 lg:grid-cols-[1fr_20rem]">
      <div className="space-y-12">
        {can.ingest && (
          <section>
            <h2 className="text-lg font-semibold">Ingest keys</h2>
            <p className="mt-1 text-sm text-muted-foreground">
              Each key can only write events into this organization. Only a hash is stored, so a lost key must be replaced.
            </p>
            <form
              className="mt-4 flex max-w-md gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                const f = e.currentTarget;
                const name = String(new FormData(f).get("name"));
                run(() => call<{ key: string }>("POST", `/o/${slug}/logs/keys`, { name }), "Key created", (r) => {
                  setSecret(r.key);
                  f.reset();
                });
              }}
            >
              <Input name="name" placeholder="api servers" required aria-label="Key name" />
              <Button type="submit" disabled={pending}>
                <KeyRound /> Create key
              </Button>
            </form>
            {keys.length > 0 && (
              <ul className="mt-4 divide-y rounded-lg border bg-card">
                {keys.map((k) => (
                  <li key={k.id} className="flex items-center gap-4 px-4 py-2.5 text-sm">
                    <code className="font-mono text-xs text-muted-foreground">{k.prefix}…</code>
                    <span className="flex-1 font-medium">{k.name}</span>
                    <span className="text-xs text-muted-foreground">{k.lastUsedAt ? `used ${ago(k.lastUsedAt)}` : "never used"}</span>
                    <ConfirmButton
                      title={`Revoke ${k.name}?`}
                      description="Senders using this key get 401 from now on."
                      confirm="Revoke key"
                      onConfirm={() => run(() => call("DELETE", `/o/${slug}/logs/keys/${k.id}`), "Key revoked")}
                    >
                      <Trash2 /> <span className="sr-only">Revoke</span>
                    </ConfirmButton>
                  </li>
                ))}
              </ul>
            )}
            <h3 className="mt-8 text-sm font-semibold">Send events</h3>
            <p className="mt-1 text-sm text-muted-foreground">
              One JSON object per line, or a JSON array. <code className="font-mono">time</code> may be RFC 3339 or a number in s, ms, µs or ns; it defaults to
              now. <code className="font-mono">labels</code> name the stream; other keys become fields.
            </p>
            <div className="relative mt-3">
              <pre className="overflow-x-auto rounded-lg bg-code p-4 font-mono text-xs leading-relaxed text-code-foreground">{curl}</pre>
              <div className="absolute top-2 right-2">
                <CopyButton text={curl} />
              </div>
            </div>
          </section>
        )}
        {can.manage && (
          <section>
            <h2 className="text-lg font-semibold">Retention</h2>
            <p className="mt-1 text-sm text-muted-foreground">Parts whose newest event is older than this are deleted. Leave it empty to keep everything.</p>
            <form
              className="mt-4 flex max-w-sm items-center gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                run(() => call<{ dropped: number }>("PUT", `/o/${slug}/logs/retention`, { days: days ? Number(days) : null }), undefined, (r) => {
                  import("sonner").then(({ toast }) => toast.success(days ? `Keeping ${days} days; ${r.dropped} part(s) dropped now` : "Keeping everything"));
                });
              }}
            >
              <Input value={days} onChange={(e) => setDays(e.target.value.replace(/\D/g, ""))} inputMode="numeric" placeholder="30" className="w-24" aria-label="Days" />
              <span className="text-sm text-muted-foreground">days</span>
              <Button type="submit" variant="outline" disabled={pending}>Save retention</Button>
            </form>
          </section>
        )}
      </div>
      {stats && (
        <aside className="h-fit rounded-lg border bg-card p-5">
          <h2 className="text-sm font-semibold">Store</h2>
          <dl className="mt-3 space-y-2 text-sm">
            <Item k="Events" v={num(stats.rows_in_parts + stats.memtable_rows)} />
            <Item k="Streams" v={num(stats.streams)} />
            <Item k="Parts" v={num(stats.parts)} />
            <Item k="On disk" v={bytes(stats.part_bytes)} />
            <Item k="Bloom filters" v={bytes(stats.bloom_bytes)} />
            {stats.min_time && <Item k="Oldest" v={nsTime(stats.min_time)} />}
            {stats.max_time && <Item k="Newest" v={nsTime(stats.max_time)} />}
          </dl>
        </aside>
      )}
      <SecretOnce
        secret={secret}
        title="Your new ingest key"
        description="Copy it now and store it with your log shipper's secrets. It won't be shown again."
        onClose={() => setSecret(null)}
      />
    </div>
  );
}

function Item({ k, v }: { k: string; v: string }) {
  return (
    <div className="flex justify-between gap-4">
      <dt className="text-muted-foreground">{k}</dt>
      <dd className="tabular-nums">{v}</dd>
    </div>
  );
}
