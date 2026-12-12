import { useEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import { ChevronLeftIcon, ChevronRightIcon, MenuIcon, MoonIcon, SearchIcon, SunIcon, TextAlignStartIcon, XIcon } from "lucide-react";
import { Link, usePathname, useRouter } from "@/lib/next";
import { Logo } from "@/components/logo";
import { useTheme } from "@/lib/theme";
import { cn } from "@/lib/utils";
import { renderMdx, type TocItem } from "./mdx";
import { loadAll, loadPage, nav, pageOrder, slugOf, type Page } from "./source";
import { DocsSearch, goTo } from "./search";

const GITHUB = "https://github.com/EV-OD/ore";

type Rendered = { page: Page; html: string; toc: TocItem[] };
const rendered = new Map<string, Rendered>();

/** the Fumadocs-style docs: sidebar from meta.json, article, "On this page" */
export function DocsView() {
  const pathname = usePathname();
  const slug = slugOf(pathname);
  const [pages, setPages] = useState<Page[] | null>(null);
  const [current, setCurrent] = useState<Rendered | null>(slug ? (rendered.get(slug) ?? null) : null);
  const [menu, setMenu] = useState(false);

  useEffect(() => void loadAll().then(setPages), []);

  useEffect(() => {
    setMenu(false);
    if (!slug) return void (document.title = "Not found · Ore Hub");
    let live = true;
    loadPage(slug).then((page) => {
      let r = rendered.get(slug);
      if (!r) {
        r = { page, ...renderMdx(page.body) };
        rendered.set(slug, r);
      }
      if (live) setCurrent(r);
    });
    return () => void (live = false);
  }, [slug]);

  const shown = current && current.page.slug === slug ? current : null;

  useEffect(() => {
    if (!shown) return;
    document.title = `${shown.page.title} · Ore Hub`;
    const id = decodeURIComponent(location.hash.slice(1));
    const el = id && document.getElementById(id);
    if (el) el.scrollIntoView();
    else window.scrollTo(0, 0);
  }, [shown]);

  const titles = useMemo(() => new Map((pages ?? []).map((p) => [p.slug, p.title])), [pages]);
  const sidebar = <Sidebar pathname={pathname} titles={titles} pages={pages} loaded={!!pages} />;

  return (
    <div className="min-h-svh">
      {/* mobile bar */}
      <header className="sticky top-0 z-30 flex h-14 items-center justify-between border-b bg-background/90 px-4 backdrop-blur md:hidden">
        <Link href="/" aria-label="Ore Hub home">
          <Logo />
        </Link>
        <button type="button" className="rounded-md p-2 hover:bg-muted" aria-label="Open navigation" aria-expanded={menu} onClick={() => setMenu(true)}>
          <MenuIcon className="size-5" />
        </button>
      </header>

      <div className="mx-auto flex max-w-[90rem]">
        <aside className="sticky top-0 hidden h-svh w-64 shrink-0 flex-col border-r bg-sidebar md:flex">{sidebar}</aside>

        <main className="min-w-0 flex-1 px-5 pt-8 pb-16 sm:px-8 lg:px-12 lg:pt-12">
          <div className="mx-auto flex max-w-[60rem] gap-12">
            <div className="min-w-0 flex-1">
              {!slug ? (
                <NotFound />
              ) : !shown ? (
                <ArticleSkeleton />
              ) : (
                <Article r={shown} titles={titles} />
              )}
            </div>
            {shown && shown.toc.length > 0 && (
              <nav className="sticky top-12 hidden max-h-[calc(100svh-6rem)] w-52 shrink-0 self-start overflow-y-auto xl:block" aria-label="On this page">
                <Toc toc={shown.toc} />
              </nav>
            )}
          </div>
        </main>
      </div>

      {menu && (
        <div className="fixed inset-0 z-50 md:hidden" role="dialog" aria-modal="true" aria-label="Navigation">
          <div className="absolute inset-0 bg-black/30" onClick={() => setMenu(false)} />
          <div className="absolute inset-y-0 left-0 flex w-[85%] max-w-72 flex-col border-r bg-sidebar shadow-xl">
            <button type="button" className="absolute top-3.5 right-3 rounded-md p-1.5 hover:bg-muted" aria-label="Close navigation" onClick={() => setMenu(false)}>
              <XIcon className="size-4" />
            </button>
            {sidebar}
          </div>
        </div>
      )}
    </div>
  );
}

function Sidebar({ pathname, titles, pages, loaded }: { pathname: string; titles: Map<string, string>; pages: Page[] | null; loaded: boolean }) {
  const { resolvedTheme, setTheme } = useTheme();
  const path = pathname.replace(/\/+$/, "") || "/docs";
  return (
    <>
      <div className="flex flex-col gap-3 px-4 pt-4 pb-2">
        <Link href="/" className="w-fit" aria-label="Ore Hub home">
          <Logo />
        </Link>
        <DocsSearch pages={pages} />
      </div>
      <nav className="min-h-0 flex-1 overflow-y-auto px-3 py-2 text-sm" aria-label="Documentation">
        {nav.map((n, i) =>
          n.type === "separator" ? (
            <p key={i} className="mt-5 mb-1 px-2 text-xs font-medium text-muted-foreground first:mt-0">
              {n.title}
            </p>
          ) : (
            <Link
              key={n.slug}
              href={n.url}
              aria-current={path === n.url ? "page" : undefined}
              className={cn(
                "block rounded-md px-2 py-1.5 text-foreground/75 transition-colors hover:bg-sidebar-accent hover:text-foreground",
                path === n.url && "bg-primary/10 font-medium text-primary hover:bg-primary/10 hover:text-primary",
              )}
            >
              {loaded ? titles.get(n.slug) : <span className="inline-block h-3 w-28 animate-pulse rounded bg-muted align-middle" />}
            </Link>
          ),
        )}
      </nav>
      <div className="flex items-center justify-between gap-2 border-t px-4 py-3 text-sm">
        <Link href="/app" className="text-muted-foreground hover:text-foreground">
          Open Ore Hub
        </Link>
        <div className="flex items-center gap-1">
          <a href={GITHUB} target="_blank" rel="noreferrer" className="rounded-md p-1.5 text-muted-foreground hover:bg-muted hover:text-foreground" aria-label="Source on GitHub">
            <svg viewBox="0 0 24 24" className="size-4" fill="currentColor" aria-hidden>
              <path d="M12 .3a12 12 0 0 0-3.8 23.4c.6.1.8-.3.8-.6v-2c-3.3.7-4-1.6-4-1.6-.6-1.4-1.4-1.8-1.4-1.8-1-.7.1-.7.1-.7 1.2.1 1.8 1.2 1.8 1.2 1 1.8 2.8 1.3 3.5 1 0-.8.4-1.3.7-1.6-2.7-.3-5.5-1.3-5.5-6 0-1.2.5-2.3 1.3-3.1-.2-.4-.6-1.6 0-3.2 0 0 1-.3 3.4 1.2a11.5 11.5 0 0 1 6 0c2.3-1.5 3.3-1.2 3.3-1.2.6 1.6.2 2.8.1 3.2.8.8 1.3 1.9 1.3 3.2 0 4.6-2.8 5.6-5.5 5.9.5.4.9 1.1.9 2.2v3.3c0 .3.1.7.8.6A12 12 0 0 0 12 .3" />
            </svg>
          </a>
          <button
            type="button"
            className="rounded-md p-1.5 text-muted-foreground hover:bg-muted hover:text-foreground"
            aria-label="Toggle theme"
            onClick={() => setTheme(resolvedTheme === "dark" ? "light" : "dark")}
          >
            {resolvedTheme === "dark" ? <SunIcon className="size-4" /> : <MoonIcon className="size-4" />}
          </button>
        </div>
      </div>
    </>
  );
}

function Article({ r, titles }: { r: Rendered; titles: Map<string, string> }) {
  const router = useRouter();
  const i = pageOrder.findIndex((p) => p.slug === r.page.slug);
  const prev = i > 0 ? pageOrder[i - 1] : null;
  const next = i >= 0 && i < pageOrder.length - 1 ? pageOrder[i + 1] : null;

  // one delegated handler for the rendered HTML: internal links, tabs, copy buttons
  const onClick = (e: MouseEvent<HTMLDivElement>) => {
    const t = e.target as HTMLElement;
    const copy = t.closest<HTMLButtonElement>("button.copy");
    if (copy) {
      const code = copy.parentElement?.querySelector("code")?.textContent ?? "";
      void navigator.clipboard?.writeText(code).then(() => {
        copy.dataset.copied = "";
        setTimeout(() => delete copy.dataset.copied, 1500);
      });
      return;
    }
    const tab = t.closest<HTMLButtonElement>("button.tab-trigger");
    if (tab) {
      const group = tab.closest(".tabs");
      if (!group) return;
      const n = tab.dataset.tab;
      group.querySelectorAll<HTMLButtonElement>(":scope > .tab-list > .tab-trigger").forEach((b) => {
        b.classList.toggle("active", b.dataset.tab === n);
        b.setAttribute("aria-selected", String(b.dataset.tab === n));
      });
      group.querySelectorAll<HTMLElement>(":scope > .tab-panel").forEach((p) => (p.hidden = p.dataset.tab !== n));
      return;
    }
    const a = t.closest<HTMLAnchorElement>("a[href]");
    const href = a?.getAttribute("href");
    if (!a || !href || e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || a.target) return;
    if (href.startsWith("/") && !href.startsWith("//") && !href.startsWith("/api/")) {
      e.preventDefault();
      goTo(href, router.push);
    }
  };

  return (
    <article>
      <h1 className="text-3xl font-semibold">{r.page.title}</h1>
      {r.page.description && <p className="mt-3 text-lg text-muted-foreground">{r.page.description}</p>}

      {r.toc.length > 0 && (
        <details className="mt-6 rounded-lg border bg-card text-sm xl:hidden">
          <summary className="flex cursor-pointer items-center gap-2 px-4 py-2.5 font-medium">
            <TextAlignStartIcon className="size-4" /> On this page
          </summary>
          <div className="border-t px-4 py-3">
            <Toc toc={r.toc} bare />
          </div>
        </details>
      )}

      <div className={cn(PROSE, "mt-8")} onClick={onClick} dangerouslySetInnerHTML={{ __html: r.html }} />

      <div className="mt-14 grid gap-3 sm:grid-cols-2">
        {prev ? (
          <Link href={prev.url} className="group flex flex-col gap-1 rounded-lg border p-4 transition-colors hover:bg-accent">
            <span className="flex items-center gap-1 text-xs text-muted-foreground">
              <ChevronLeftIcon className="size-3.5" /> Previous
            </span>
            <span className="font-medium">{titles.get(prev.slug) ?? " "}</span>
          </Link>
        ) : (
          <span />
        )}
        {next && (
          <Link href={next.url} className="group flex flex-col items-end gap-1 rounded-lg border p-4 text-right transition-colors hover:bg-accent">
            <span className="flex items-center gap-1 text-xs text-muted-foreground">
              Next <ChevronRightIcon className="size-3.5" />
            </span>
            <span className="font-medium">{titles.get(next.slug) ?? " "}</span>
          </Link>
        )}
      </div>
    </article>
  );
}

/** "On this page": h2/h3 links; highlights the heading scrolled to */
function Toc({ toc, bare }: { toc: TocItem[]; bare?: boolean }) {
  const [active, setActive] = useState<string | null>(null);
  const ids = useRef(toc.map((t) => t.id));
  ids.current = toc.map((t) => t.id);
  useEffect(() => {
    if (bare) return;
    const onScroll = () => {
      let cur: string | null = null;
      for (const id of ids.current) {
        const el = document.getElementById(id);
        if (el && el.getBoundingClientRect().top < 120) cur = id;
      }
      // at the bottom of the page the last headings can't reach the top: pick the last one
      if (window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 4) cur = ids.current[ids.current.length - 1] ?? cur;
      setActive(cur ?? ids.current[0] ?? null);
    };
    onScroll();
    window.addEventListener("scroll", onScroll, { passive: true });
    return () => window.removeEventListener("scroll", onScroll);
  }, [toc, bare]);
  return (
    <div className="text-sm">
      {!bare && (
        <p className="mb-3 flex items-center gap-2 font-medium">
          <TextAlignStartIcon className="size-4" /> On this page
        </p>
      )}
      <ul className={cn(!bare && "border-l")}>
        {toc.map((t) => (
          <li key={t.id}>
            <a
              href={`#${t.id}`}
              className={cn(
                "-ml-px block border-l border-transparent py-1 text-muted-foreground transition-colors hover:text-foreground",
                bare ? "border-0" : t.depth === 3 ? "pl-6" : "pl-3",
                bare && t.depth === 3 && "pl-3",
                !bare && active === t.id && "border-primary text-primary hover:text-primary",
              )}
            >
              {t.text}
            </a>
          </li>
        ))}
      </ul>
    </div>
  );
}

function ArticleSkeleton() {
  return (
    <div className="animate-pulse" aria-busy="true">
      <div className="h-8 w-2/3 rounded bg-muted" />
      <div className="mt-4 h-5 w-full rounded bg-muted" />
      <div className="mt-10 space-y-3">
        {[90, 100, 80, 95, 60].map((w, i) => (
          <div key={i} className="h-4 rounded bg-muted" style={{ width: `${w}%` }} />
        ))}
      </div>
    </div>
  );
}

function NotFound() {
  return (
    <div className="py-20 text-center">
      <h1 className="text-2xl font-semibold">Page not found</h1>
      <p className="mt-2 text-muted-foreground">There is no docs page at this address.</p>
      <Link href="/docs" className="mt-6 inline-block text-primary underline underline-offset-4">
        Back to the docs
      </Link>
    </div>
  );
}

/** prose styles for the rendered markdown (no typography plugin) */
const PROSE = cn(
  "text-[15px] leading-7 text-foreground/90 [&>*:first-child]:mt-0",
  "[&_p]:my-4 [&_strong]:font-semibold [&_strong]:text-foreground [&_hr]:my-10",
  // headings
  "[&_h2]:mt-12 [&_h2]:mb-4 [&_h2]:scroll-mt-20 [&_h2]:text-2xl [&_h2]:font-semibold [&_h2]:text-foreground",
  "[&_h3]:mt-9 [&_h3]:mb-3 [&_h3]:scroll-mt-20 [&_h3]:text-lg [&_h3]:font-semibold [&_h3]:text-foreground",
  "[&_h4]:mt-6 [&_h4]:mb-2 [&_h4]:scroll-mt-20 [&_h4]:font-semibold [&_h4]:text-foreground",
  "[&_a.anchor]:[font-weight:inherit] [&_a.anchor]:text-inherit [&_a.anchor]:no-underline [&_a.anchor:hover]:underline [&_a.anchor:hover]:decoration-muted-foreground/40",
  // links
  "[&_a]:font-medium [&_a]:text-primary [&_a]:underline [&_a]:decoration-primary/40 [&_a]:underline-offset-4 [&_a:hover]:decoration-primary",
  // lists
  "[&_ul]:my-4 [&_ul]:list-disc [&_ul]:pl-6 [&_ol]:my-4 [&_ol]:list-decimal [&_ol]:pl-6 [&_li]:my-1.5 [&_li]:pl-1 [&_li>p]:my-1 [&_li::marker]:text-muted-foreground",
  "[&_blockquote]:my-4 [&_blockquote]:border-l-2 [&_blockquote]:pl-4 [&_blockquote]:text-muted-foreground",
  // inline code
  "[&_:not(pre)>code]:rounded-md [&_:not(pre)>code]:border [&_:not(pre)>code]:bg-muted [&_:not(pre)>code]:px-1.5 [&_:not(pre)>code]:py-px [&_:not(pre)>code]:font-mono [&_:not(pre)>code]:text-[0.85em] [&_:not(pre)>code]:[font-variant-ligatures:none] [&_:not(pre)>code]:[box-decoration-break:clone]",
  // tables
  "[&_table]:my-6 [&_table]:block [&_table]:w-full [&_table]:overflow-x-auto [&_table]:border-collapse [&_table]:text-sm",
  "[&_th]:border-b [&_th]:px-3 [&_th]:py-2 [&_th]:text-left [&_th]:font-semibold [&_th]:text-foreground [&_th]:whitespace-nowrap",
  "[&_td]:border-b [&_td]:px-3 [&_td]:py-2 [&_td]:align-top [&_th:first-child]:pl-0 [&_td:first-child]:pl-0",
  // code blocks
  "[&_.codeblock]:relative [&_.codeblock]:my-5 [&_.codeblock]:overflow-hidden [&_.codeblock]:rounded-lg [&_.codeblock]:bg-code [&_.codeblock]:text-code-foreground",
  "[&_figcaption]:border-b [&_figcaption]:border-white/10 [&_figcaption]:px-4 [&_figcaption]:py-2 [&_figcaption]:pr-12 [&_figcaption]:font-mono [&_figcaption]:text-xs [&_figcaption]:text-white/50",
  "[&_pre]:overflow-x-auto [&_pre]:px-4 [&_pre]:py-3.5 [&_pre]:font-mono [&_pre]:text-[13px] [&_pre]:leading-6 [&_pre]:[font-variant-ligatures:none]",
  "[&_.tk-c]:text-white/40 [&_.tk-s]:text-[#d6b25a] [&_.tk-k]:text-[#6fcfae] [&_.tk-n]:text-[#a9c4ea]",
  "[&_.copy]:absolute [&_.copy]:top-1 [&_.copy]:right-1.5 [&_.copy]:rounded-md [&_.copy]:p-1.5 [&_.copy]:text-white/50 [&_.copy]:opacity-0 [&_.copy]:transition-opacity",
  "[&_.codeblock:hover_.copy]:opacity-100 [&_.copy:focus-visible]:opacity-100 [&_.copy:hover]:bg-white/10 [&_.copy:hover]:text-white [&_.copy[data-copied]]:text-[#6fcfae] [&_.copy[data-copied]]:opacity-100",
  // callouts
  "[&_.callout]:my-6 [&_.callout]:flex [&_.callout]:gap-3 [&_.callout]:rounded-lg [&_.callout]:border [&_.callout]:px-4 [&_.callout]:py-3 [&_.callout]:text-sm [&_.callout]:leading-6",
  "[&_.callout-body]:min-w-0 [&_.callout-body]:flex-1 [&_.callout-body>p]:my-1 [&_.callout-title]:font-semibold [&_.callout-title]:text-foreground",
  "[&_.callout-icon]:mt-1.5 [&_.callout-icon]:shrink-0 [&_.callout-info_.callout-icon]:text-primary [&_.callout-warn_.callout-icon]:text-pyrite [&_.callout-error_.callout-icon]:text-destructive",
  "[&_.callout-info]:bg-card [&_.callout-warn]:border-pyrite/40 [&_.callout-warn]:bg-pyrite/5 [&_.callout-error]:border-destructive/40 [&_.callout-error]:bg-destructive/5",
  // cards
  "[&_.cards]:my-6 [&_.cards]:grid [&_.cards]:gap-3 sm:[&_.cards]:grid-cols-2",
  "[&_.card]:flex [&_.card]:flex-col [&_.card]:gap-1 [&_.card]:rounded-lg [&_.card]:border [&_.card]:bg-card [&_.card]:p-4 [&_.card]:font-normal [&_.card]:no-underline [&_.card]:transition-colors [&_.card:hover]:bg-accent",
  "[&_.card-title]:font-medium [&_.card-title]:text-foreground [&_.card-desc]:text-sm [&_.card-desc]:leading-snug [&_.card-desc]:text-muted-foreground",
  // steps
  "[&_.steps]:my-8 [&_.steps]:ml-3.5 [&_.steps]:border-l [&_.steps]:pl-7",
  "[&_.step]:relative [&_.step]:pb-6 [&_.step:last-child]:pb-0",
  "[&_.step-num]:absolute [&_.step-num]:top-0 [&_.step-num]:-left-[42.5px] [&_.step-num]:flex [&_.step-num]:size-7 [&_.step-num]:items-center [&_.step-num]:justify-center [&_.step-num]:rounded-full [&_.step-num]:bg-secondary [&_.step-num]:text-xs [&_.step-num]:font-semibold [&_.step-num]:text-foreground",
  "[&_.step-num+*]:mt-0",
  // tabs
  "[&_.tabs]:my-6 [&_.tabs]:overflow-hidden [&_.tabs]:rounded-lg [&_.tabs]:border [&_.tabs]:bg-card",
  "[&_.tab-list]:flex [&_.tab-list]:gap-1 [&_.tab-list]:overflow-x-auto [&_.tab-list]:border-b [&_.tab-list]:px-2",
  "[&_.tab-trigger]:-mb-px [&_.tab-trigger]:border-b-2 [&_.tab-trigger]:border-transparent [&_.tab-trigger]:px-2.5 [&_.tab-trigger]:py-2 [&_.tab-trigger]:text-sm [&_.tab-trigger]:whitespace-nowrap [&_.tab-trigger]:text-muted-foreground [&_.tab-trigger:hover]:text-foreground",
  "[&_.tab-trigger.active]:border-primary [&_.tab-trigger.active]:font-medium [&_.tab-trigger.active]:text-foreground",
  "[&_.tab-panel]:px-4 [&_.tab-panel>:first-child]:mt-4 [&_.tab-panel>:last-child]:mb-4",
);
