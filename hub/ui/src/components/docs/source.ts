/**
 * The docs content, read at build time from the old Fumadocs folder
 * (web/content/docs): one lazy chunk per .mdx page, meta.json files eagerly.
 */
import { headingsOf, parseFrontmatter, type Frontmatter, type TocItem } from "./mdx";

const ROOT = "../../../../../web/content/docs/";

const files = import.meta.glob<string>("../../../../../web/content/docs/**/*.mdx", { query: "?raw", import: "default" });
const metas = import.meta.glob<{ title?: string; pages?: string[] }>("../../../../../web/content/docs/**/meta.json", { eager: true, import: "default" });

/** "hub/install" -> "/docs/hub/install"; "hub/index" -> "/docs/hub"; "index" -> "/docs" */
export function urlOf(slug: string) {
  const s = slug.replace(/(^|\/)index$/, "");
  return s ? `/docs/${s}` : "/docs";
}

/** path after /docs -> page slug, or null when there's no such page */
export function slugOf(path: string): string | null {
  const s = path.replace(/^\/docs\/?/, "").replace(/\/+$/, "");
  for (const cand of s ? [s, `${s}/index`] : ["index"]) if (files[`${ROOT}${cand}.mdx`]) return cand;
  return null;
}

export type NavItem = { type: "page"; slug: string; url: string } | { type: "separator"; title: string };

/** Fumadocs meta.json order: "page", "---Separator---", "...folder" (folder's pages spread in place) */
function walk(dir: string): NavItem[] {
  const meta = metas[`${ROOT}${dir}meta.json`];
  const pages = meta?.pages ?? Object.keys(files).filter((k) => k.startsWith(ROOT + dir) && !k.slice((ROOT + dir).length).includes("/")).map((k) => k.slice((ROOT + dir).length, -4));
  const out: NavItem[] = [];
  for (const p of pages) {
    const sep = /^---(.*)---$/.exec(p);
    if (sep) out.push({ type: "separator", title: sep[1] });
    else if (p.startsWith("...")) out.push(...walk(`${dir}${p.slice(3)}/`));
    else if (files[`${ROOT}${dir}${p}.mdx`]) out.push({ type: "page", slug: dir + p, url: urlOf(dir + p) });
    else if (metas[`${ROOT}${dir}${p}/meta.json`] || files[`${ROOT}${dir}${p}/index.mdx`]) out.push(...walk(`${dir}${p}/`));
  }
  return out;
}

export const nav: NavItem[] = walk("");
export const pageOrder = nav.filter((n): n is Extract<NavItem, { type: "page" }> => n.type === "page");

export type Page = Frontmatter & { slug: string; url: string; body: string; headings: TocItem[] };

const cache = new Map<string, Promise<Page>>();

export function loadPage(slug: string): Promise<Page> {
  let p = cache.get(slug);
  if (!p) {
    const load = files[`${ROOT}${slug}.mdx`];
    p = load().then((raw) => {
      const { data, body } = parseFrontmatter(raw);
      return { ...data, title: data.title || slug, slug, url: urlOf(slug), body, headings: headingsOf(body) };
    });
    cache.set(slug, p);
  }
  return p;
}

/** every page (for nav titles and search); each is its own small chunk */
let all: Promise<Page[]> | null = null;
export function loadAll(): Promise<Page[]> {
  all ??= Promise.all(pageOrder.map((n) => loadPage(n.slug)));
  return all;
}
