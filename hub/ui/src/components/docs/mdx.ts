/**
 * MDX docs -> HTML without an MDX compiler: the few JSX components the docs use
 * (Callout, Cards/Card, Steps/Step, Tabs/Tab) become HTML blocks in a
 * preprocessing pass, and marked renders the rest. Fenced code is left alone.
 */
import { Marked, type Tokens } from "marked";

export type Frontmatter = { title: string; description: string };
export type TocItem = { depth: number; id: string; text: string };

/** split `---\ntitle: ...\n---` off the top of an MDX file */
export function parseFrontmatter(src: string): { data: Frontmatter; body: string } {
  const data: Frontmatter = { title: "", description: "" };
  const m = /^---\r?\n([\s\S]*?)\r?\n---\r?\n?/.exec(src);
  if (!m) return { data, body: src };
  for (const line of m[1].split(/\r?\n/)) {
    const kv = /^(\w+):\s*(.*)$/.exec(line);
    if (!kv) continue;
    let v = kv[2].trim();
    if (/^(["']).*\1$/.test(v)) v = v.slice(1, -1);
    if (kv[1] === "title") data.title = v;
    if (kv[1] === "description") data.description = v;
  }
  return { data, body: src.slice(m[0].length) };
}

export const escapeHtml = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/** GitHub-style heading ids, like Fumadocs: lower case, punctuation dropped, spaces to dashes */
export function slugify(text: string) {
  return text
    .toLowerCase()
    .trim()
    .replace(/[^\p{L}\p{M}\p{N}\p{Pc} -]/gu, "")
    .replace(/ /g, "-");
}

function uniqueId(base: string, seen: Map<string, number>) {
  const n = seen.get(base) ?? 0;
  seen.set(base, n + 1);
  return n ? `${base}-${n}` : base;
}

/** JSX string props: title="..." / title='...' / items={["a", "b"]} */
function props(attrs: string): Record<string, string | string[]> {
  const out: Record<string, string | string[]> = {};
  for (const m of attrs.matchAll(/(\w+)=(?:"([^"]*)"|'([^']*)'|\{(\[[^\]]*\])\})/g)) {
    if (m[4] !== undefined) {
      try {
        out[m[1]] = JSON.parse(m[4]) as string[];
      } catch {
        out[m[1]] = [];
      }
    } else out[m[1]] = m[2] ?? m[3] ?? "";
  }
  return out;
}

const svg = (d: string) =>
  `<svg class="callout-icon" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${d}</svg>`;
const CALLOUT_ICON: Record<string, string> = {
  info: svg('<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>'),
  warn: svg('<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>'),
  error: svg('<circle cx="12" cy="12" r="10"/><path d="m15 9-6 6"/><path d="m9 9 6 6"/>'),
};

const str = (v: string | string[] | undefined) => (typeof v === "string" ? v : "");

/** turn the JSX components into HTML blocks marked passes through (blank lines around them so the markdown inside is parsed) */
export function preprocess(body: string): string {
  const out: string[] = [];
  const tabs: { items: string[]; next: number }[] = [];
  let steps = 0;
  let fence: string | null = null;
  const block = (html: string) => out.push("", html, "");

  for (const raw of body.split(/\r?\n/)) {
    const line = raw.trim();
    // fenced code: copied untouched (dedented only by marked)
    const f = /^(`{3,}|~{3,})/.exec(line);
    if (fence) {
      out.push(raw);
      if (f && line.startsWith(fence) && line.slice(f[1].length).trim() === "") fence = null;
      continue;
    }
    if (f) {
      fence = f[1];
      out.push(raw);
      continue;
    }

    let m: RegExpExecArray | null;
    if ((m = /^<Callout\b([^>]*)>(.*)$/.exec(line))) {
      const p = props(m[1]);
      const type = str(p.type) || "info";
      const kind = type === "warn" || type === "warning" ? "warn" : type === "error" ? "error" : "info";
      block(
        `<div class="callout callout-${kind}">${CALLOUT_ICON[kind]}<div class="callout-body">` +
          (p.title ? `<p class="callout-title">${escapeHtml(str(p.title))}</p>` : ""),
      );
      let rest = m[2];
      const closed = rest.endsWith("</Callout>");
      if (closed) rest = rest.slice(0, -"</Callout>".length);
      if (rest.trim()) out.push(rest.trim());
      if (closed) block("</div></div>");
    } else if (line === "</Callout>") block("</div></div>");
    // cards: one raw HTML block with no blank lines inside, so marked doesn't wrap them in <p>
    else if (line === "<Cards>") out.push("", '<div class="cards">');
    else if (line === "</Cards>") out.push("</div>", "");
    else if ((m = /^<Card\b(.*?)\/?>(?:<\/Card>)?$/.exec(line))) {
      const p = props(m[1]);
      const href = str(p.href);
      const inner = `<span class="card-title">${escapeHtml(str(p.title))}</span>` + (p.description ? `<span class="card-desc">${escapeHtml(str(p.description))}</span>` : "");
      // inside the cards div: no blank lines, so the block stays raw HTML
      out.push(href ? `<a class="card" href="${escapeHtml(href)}">${inner}</a>` : `<div class="card">${inner}</div>`);
    } else if (line === "<Steps>") {
      steps = 0;
      block('<div class="steps">');
    } else if (line === "</Steps>") block("</div>");
    else if (line === "<Step>") {
      steps++;
      block(`<div class="step"><div class="step-num" aria-hidden="true">${steps}</div>`);
    } else if (line === "</Step>") block("</div>");
    else if ((m = /^<Tabs\b([^>]*)>$/.exec(line))) {
      const items = (props(m[1]).items as string[] | undefined) ?? [];
      tabs.push({ items, next: 0 });
      const buttons = items
        .map((t, i) => `<button type="button" role="tab" class="tab-trigger${i === 0 ? " active" : ""}" data-tab="${i}" aria-selected="${i === 0}">${escapeHtml(t)}</button>`)
        .join("");
      block(`<div class="tabs"><div class="tab-list" role="tablist">${buttons}</div>`);
    } else if (line === "</Tabs>") {
      tabs.pop();
      block("</div>");
    } else if ((m = /^<Tab\b([^>]*)>$/.exec(line))) {
      const t = tabs[tabs.length - 1];
      const value = str(props(m[1]).value);
      let i = t ? t.items.indexOf(value) : -1;
      if (i < 0) i = t ? t.next : 0;
      if (t) t.next = i + 1;
      block(`<div class="tab-panel" role="tabpanel" data-tab="${i}"${i === 0 ? "" : " hidden"}>`);
    } else if (line === "</Tab>") block("</div>");
    else out.push(raw);
  }
  return out.join("\n");
}

// ---- tiny highlighter: comments, strings, numbers, keywords ----

const KEYWORDS: Record<string, string> = {
  rust:
    "fn let reg static const if else while loop for in repeat return break continue struct enum match import once asm naked extern target true false as sizeof static_assert u8 u16 u32 u64 i8 i16 i32 i64 usize ptr",
  sql: "select from where and or not insert into values update set delete create table index on as join left right inner outer group by order limit having since between of last search stats count sort take parse timechart lookup changes tail desc asc null is",
  bash: "export cd sudo echo if then fi for do done in",
  qml: "import true false",
};
const LANG: Record<string, string> = { ore: "rust", rs: "rust", sh: "bash", shell: "bash", zsh: "bash", console: "bash", oml: "qml", assay: "sql" };

function highlight(code: string, lang: string): string {
  const l = LANG[lang] ?? lang;
  if (!["rust", "sql", "bash", "json", "qml"].includes(l)) return escapeHtml(code);
  const comment = l === "bash" ? "#[^\\n]*" : l === "sql" ? "--[^\\n]*" : l === "json" ? "(?!)" : "\\/\\/[^\\n]*";
  const kw = KEYWORDS[l] ? `\\b(?:${KEYWORDS[l].split(" ").join("|")})\\b` : "(?!)";
  const re = new RegExp(`(${comment})|("(?:\\\\.|[^"\\\\\\n])*"|'(?:\\\\.|[^'\\\\\\n])*')|(\\b(?:0x[0-9a-fA-F_]+|\\d[\\d_]*(?:\\.\\d+)?)\\b)|(${kw})`, "g");
  let out = "";
  let last = 0;
  for (const m of code.matchAll(re)) {
    const i = m.index ?? 0;
    out += escapeHtml(code.slice(last, i));
    const cls = m[1] ? "tk-c" : m[2] ? "tk-s" : m[3] ? "tk-n" : "tk-k";
    out += `<span class="${cls}">${escapeHtml(m[0])}</span>`;
    last = i + m[0].length;
  }
  return out + escapeHtml(code.slice(last));
}

const COPY_ICON =
  '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect width="14" height="14" x="8" y="8" rx="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/></svg>';

const stripTags = (html: string) =>
  html
    .replace(/<[^>]+>/g, "")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&amp;/g, "&");

/** markdown -> HTML plus the h2/h3 list for "On this page" */
export function renderMdx(body: string): { html: string; toc: TocItem[] } {
  const toc: TocItem[] = [];
  const seen = new Map<string, number>();
  const marked = new Marked({ gfm: true });
  marked.use({
    renderer: {
      heading(this: { parser: { parseInline: (t: Tokens.Heading["tokens"]) => string } }, { tokens, depth }: Tokens.Heading) {
        const inner = this.parser.parseInline(tokens);
        const text = stripTags(inner);
        const id = uniqueId(slugify(text), seen);
        if (depth === 2 || depth === 3) toc.push({ depth, id, text });
        return `<h${depth} id="${id}"><a class="anchor" href="#${id}">${inner}</a></h${depth}>\n`;
      },
      code({ text, lang }: Tokens.Code) {
        const info = (lang ?? "").trim();
        const name = info.split(/\s+/)[0] ?? "";
        const title = /title=(?:"([^"]*)"|'([^']*)')/.exec(info);
        const t = title ? (title[1] ?? title[2]) : "";
        return (
          `<figure class="codeblock">` +
          (t ? `<figcaption>${escapeHtml(t)}</figcaption>` : "") +
          `<button type="button" class="copy" aria-label="Copy code" title="Copy">${COPY_ICON}</button>` +
          `<pre><code${name ? ` data-lang="${escapeHtml(name)}"` : ""}>${highlight(text.replace(/\n$/, ""), name)}</code></pre></figure>\n`
        );
      },
      link(this: { parser: { parseInline: (t: Tokens.Link["tokens"]) => string } }, { href, title, tokens }: Tokens.Link) {
        const inner = this.parser.parseInline(tokens);
        const ext = /^https?:/.test(href);
        return `<a href="${escapeHtml(href)}"${title ? ` title="${escapeHtml(title)}"` : ""}${ext ? ' target="_blank" rel="noreferrer"' : ""}>${inner}</a>`;
      },
    },
  });
  const html = marked.parse(preprocess(body), { async: false }) as string;
  return { html, toc };
}

/** headings of a page without rendering it, for search */
export function headingsOf(body: string): TocItem[] {
  const out: TocItem[] = [];
  const seen = new Map<string, number>();
  let fence = false;
  for (const line of body.split(/\r?\n/)) {
    if (/^\s*(```|~~~)/.test(line)) fence = !fence;
    if (fence) continue;
    const m = /^(#{1,6})\s+(.*?)\s*#*$/.exec(line);
    if (!m) continue;
    const text = m[2].replace(/`([^`]*)`/g, "$1").replace(/\*\*/g, "").replace(/\[([^\]]*)\]\([^)]*\)/g, "$1");
    const id = uniqueId(slugify(text), seen);
    if (m[1].length === 2 || m[1].length === 3) out.push({ depth: m[1].length, id, text });
  }
  return out;
}
