/**
 * Splits a SQL script into statements the way the Hub's server does
 * (hub/internal/hub/sqlide.go splitSQL): semicolons outside strings, quoted
 * names, comments, dollar quotes and BEGIN ATOMIC bodies. Offsets are string
 * (UTF-16) indexes, ready for Monaco.
 */
export type Stmt = { start: number; end: number; text: string; words: string[] };

const identStart = (c: string) => /[A-Za-z_\u0080-￿]/.test(c);
const identPart = (c: string) => /[A-Za-z0-9_$\u0080-￿]/.test(c);

function skipQuoted(s: string, i: number, q: string, backslash: boolean) {
  for (let j = i + 1; j < s.length; j++) {
    if (backslash && s[j] === "\\") j++;
    else if (s[j] === q) {
      if (s[j + 1] === q) j++;
      else return j + 1;
    }
  }
  return s.length;
}

function dollarTag(s: string, i: number) {
  if (s[i + 1] === "$") return "$$";
  if (!s[i + 1] || !identStart(s[i + 1])) return "";
  let j = i + 1;
  while (j < s.length && identPart(s[j]) && s[j] !== "$") j++;
  return s[j] === "$" ? s.slice(i, j + 1) : "";
}

export function splitSql(src: string): Stmt[] {
  const out: Stmt[] = [];
  let codeAt = -1;
  let words: string[] = [];
  let atomic = 0;
  const flush = (end: number) => {
    if (codeAt >= 0) {
      const text = src.slice(codeAt, end).replace(/\s+$/, "");
      out.push({ start: codeAt, end: codeAt + text.length, text, words });
    }
    codeAt = -1;
    words = [];
    atomic = 0;
  };
  const code = (i: number) => {
    if (codeAt < 0) codeAt = i;
  };
  let i = 0;
  while (i < src.length) {
    const c = src[i];
    if (c === "-" && src[i + 1] === "-") {
      while (i < src.length && src[i] !== "\n") i++;
    } else if (c === "/" && src[i + 1] === "*") {
      let depth = 0;
      while (i < src.length) {
        if (src[i] === "/" && src[i + 1] === "*") {
          depth++;
          i += 2;
        } else if (src[i] === "*" && src[i + 1] === "/") {
          depth--;
          i += 2;
          if (depth === 0) break;
        } else i++;
      }
    } else if (c === "'" || c === '"') {
      code(i);
      i = skipQuoted(src, i, c, false);
    } else if (c === "$") {
      code(i);
      const tag = dollarTag(src, i);
      if (tag) {
        const end = src.indexOf(tag, i + tag.length);
        i = end < 0 ? src.length : end + tag.length;
      } else i++;
    } else if (identStart(c)) {
      code(i);
      let j = i + 1;
      while (j < src.length && identPart(src[j])) j++;
      const w = src.slice(i, j).toLowerCase();
      if (w === "e" && src[j] === "'") {
        i = skipQuoted(src, j, "'", true);
        continue;
      }
      if (w === "atomic" && words[words.length - 1] === "begin") atomic++;
      else if (atomic > 0 && w === "case") atomic++;
      else if (atomic > 0 && w === "end") atomic--;
      words.push(w);
      i = j;
    } else if (c === ";" && atomic === 0) {
      flush(i);
      i++;
    } else if (/\s/.test(c)) {
      i++;
    } else {
      code(i);
      i++;
    }
  }
  flush(src.length);
  return out;
}

/**
 * The statement to run for a cursor at `offset`: the one it is in, or else the
 * closest one before it (the cursor sits after its semicolon), or the next one.
 */
export function statementAt(src: string, offset: number): Stmt | null {
  const all = splitSql(src);
  if (!all.length) return null;
  let before: Stmt | null = null;
  for (const s of all) {
    // a cursor right after the semicolon still belongs to the statement
    if (offset >= s.start && offset <= s.end + 1) return s;
    if (s.end < offset) before = s;
  }
  if (before) {
    // only whitespace/comments between it and the cursor
    return before;
  }
  return all[0];
}

/** PostgreSQL error positions count characters (code points); Monaco counts UTF-16 units */
export function codePointsToIndex(s: string, cp: number) {
  let idx = 0;
  for (let n = 0; n < cp && idx < s.length; n++) {
    const code = s.codePointAt(idx)!;
    idx += code > 0xffff ? 2 : 1;
  }
  return idx;
}

export const isDml = (s: Stmt) => ["insert", "update", "delete", "merge"].some((w) => s.words.includes(w)) || ["create", "drop", "alter", "truncate", "call", "do", "grant", "revoke", "copy"].includes(s.words[0]);
