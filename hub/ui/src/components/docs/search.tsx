import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { FileTextIcon, HashIcon, SearchIcon } from "lucide-react";
import { useRouter } from "@/lib/next";
import { cn } from "@/lib/utils";
import type { Page } from "./source";

/** client-side navigation to a docs href; same page + #hash just scrolls */
export function goTo(href: string, push: (to: string) => void) {
  const [p, hash] = href.split("#");
  if (p === "" || p === location.pathname) {
    history.pushState(null, "", href);
    if (hash) document.getElementById(decodeURIComponent(hash))?.scrollIntoView();
  } else push(href);
}

type Hit = { url: string; title: string; sub?: string; heading: boolean; hay: string; rank: number };

/** search box over page titles, descriptions and h2/h3 headings; ⌘K or / focuses it */
export function DocsSearch({ pages }: { pages: Page[] | null }) {
  const router = useRouter();
  const [q, setQ] = useState("");
  const [open, setOpen] = useState(false);
  const [sel, setSel] = useState(0);
  const input = useRef<HTMLInputElement>(null);

  const index = useMemo<Hit[]>(() => {
    const out: Hit[] = [];
    for (const p of pages ?? []) {
      out.push({ url: p.url, title: p.title, sub: p.description, heading: false, hay: `${p.title} ${p.description}`.toLowerCase(), rank: 0 });
      for (const h of p.headings) out.push({ url: `${p.url}#${h.id}`, title: h.text, sub: p.title, heading: true, hay: `${h.text} ${p.title}`.toLowerCase(), rank: 0 });
    }
    return out;
  }, [pages]);

  const hits = useMemo(() => {
    const words = q.toLowerCase().split(/\s+/).filter(Boolean);
    if (!words.length) return [];
    return index
      .filter((h) => words.every((w) => h.hay.includes(w)))
      .map((h) => {
        const t = h.title.toLowerCase();
        // title match first, then pages before headings
        const rank = (words.every((w) => t.includes(w)) ? 0 : 2) + (t.startsWith(words[0]) ? 0 : 1) + (h.heading ? 0.5 : 0);
        return { ...h, rank };
      })
      .sort((a, b) => a.rank - b.rank)
      .slice(0, 12);
  }, [q, index]);

  useEffect(() => setSel(0), [q]);

  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      const typing = e.target instanceof HTMLElement && /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName);
      if (((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") || (e.key === "/" && !typing)) {
        // the sidebar is rendered twice (desktop + mobile drawer): focus the visible one
        if (!input.current || input.current.offsetParent === null) return;
        e.preventDefault();
        input.current.focus();
        input.current.select();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const go = (h: Hit) => {
    setOpen(false);
    setQ("");
    input.current?.blur();
    goTo(h.url, router.push);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setSel((s) => Math.min(s + 1, hits.length - 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setSel((s) => Math.max(s - 1, 0));
    } else if (e.key === "Enter" && hits[sel]) {
      e.preventDefault();
      go(hits[sel]);
    } else if (e.key === "Escape") {
      setOpen(false);
      input.current?.blur();
    }
  };

  return (
    <div className="relative">
      <SearchIcon className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" />
      <input
        ref={input}
        type="search"
        value={q}
        placeholder="Search docs"
        aria-label="Search docs"
        role="combobox"
        aria-expanded={open && !!q}
        aria-controls="docs-search-results"
        autoComplete="off"
        spellCheck={false}
        className="h-9 w-full rounded-lg border bg-background pr-12 pl-8 text-sm outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50"
        onInput={(e) => {
          setQ((e.target as HTMLInputElement).value);
          setOpen(true);
        }}
        onFocus={() => setOpen(true)}
        onBlur={() => setTimeout(() => setOpen(false), 150)}
        onKeyDown={onKeyDown}
      />
      <kbd className="pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 rounded border bg-muted px-1.5 font-mono text-[10px] text-muted-foreground">⌘K</kbd>
      {open && q.trim() && (
        <ul id="docs-search-results" role="listbox" className="absolute top-full right-0 left-0 z-40 mt-1 max-h-[60vh] w-[min(22rem,calc(100vw-2rem))] overflow-y-auto rounded-lg border bg-popover p-1 text-sm shadow-lg">
          {!pages ? (
            <li className="px-3 py-2 text-muted-foreground">Loading…</li>
          ) : hits.length === 0 ? (
            <li className="px-3 py-2 text-muted-foreground">No results</li>
          ) : (
            hits.map((h, i) => (
              <li key={h.url} role="option" aria-selected={i === sel}>
                <button
                  type="button"
                  className={cn("flex w-full items-start gap-2.5 rounded-md px-2.5 py-2 text-left", i === sel && "bg-accent text-accent-foreground")}
                  onMouseDown={(e) => e.preventDefault()}
                  onMouseEnter={() => setSel(i)}
                  onClick={() => go(h)}
                >
                  {h.heading ? <HashIcon className="mt-0.5 size-4 shrink-0 text-muted-foreground" /> : <FileTextIcon className="mt-0.5 size-4 shrink-0 text-muted-foreground" />}
                  <span className="min-w-0">
                    <span className="block truncate font-medium">{h.title}</span>
                    {h.sub && <span className="line-clamp-2 text-xs text-muted-foreground">{h.sub}</span>}
                  </span>
                </button>
              </li>
            ))
          )}
        </ul>
      )}
    </div>
  );
}
