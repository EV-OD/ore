import type * as M from "monaco-editor";
import type { Monaco } from "@/components/editor/monaco";
import { ident, relName, type Relation, type Schema } from "./api";
import { splitSql } from "./split";

/** the schema each editor model completes against, keyed by model URI */
const schemas = new Map<string, Schema>();
export function setCompletionSchema(model: M.editor.ITextModel | null | undefined, schema: Schema | null) {
  if (!model) return;
  if (schema) schemas.set(model.uri.toString(), schema);
  else schemas.delete(model.uri.toString());
}

const KEYWORDS = `select from where and or not in is null like ilike between exists distinct on as join left right full inner outer cross natural
lateral using group by having order asc desc nulls first last limit offset fetch next rows only union all intersect except with recursive
insert into values default returning update set delete merge matched when then else end case cast coalesce nullif greatest least
create table view materialized index unique primary key foreign references check constraint alter add drop column rename to
type schema sequence function procedure trigger extension if exists cascade restrict truncate grant revoke on to begin commit rollback
savepoint release transaction isolation level read write committed repeatable serializable explain analyze verbose buffers format
vacuum reindex cluster comment copy lock share mode nowait skip locked for window partition over range preceding following current row
filter within array interval timestamp timestamptz date time boolean true false integer bigint smallint numeric text varchar char jsonb json uuid
show reset do language plpgsql returns return declare call listen notify`.split(/\s+/);

const FUNCS = `count sum avg min max string_agg array_agg json_agg jsonb_agg bool_and bool_or now current_date current_timestamp date_trunc
extract age to_char to_date to_timestamp generate_series row_number rank dense_rank lag lead first_value last_value ntile percentile_cont
lower upper length substring trim replace split_part regexp_replace regexp_matches concat format left right position md5 random round
floor ceil abs jsonb_build_object json_build_object jsonb_array_elements jsonb_each jsonb_set to_jsonb unnest pg_size_pretty
pg_total_relation_size pg_sleep pg_cancel_backend version current_user current_database txid_current`.split(/\s+/);

const STOP = new Set(["where", "join", "on", "left", "right", "inner", "outer", "full", "cross", "group", "order", "limit", "using", "natural", "lateral", "set", "values", "union", "having", "window", "offset", "fetch", "for", "returning", "select", "as"]);

/** tables named in a statement, with their aliases */
function tablesIn(text: string, schema: Schema) {
  const found: { rel: Relation; alias?: string }[] = [];
  const name = `(?:"(?:[^"]|"")+"|[A-Za-z_][\\w$]*)`;
  const re = new RegExp(`\\b(?:from|join|update|into|table)\\s+(${name}(?:\\s*\\.\\s*${name})?)(?:\\s+(?:as\\s+)?(${name}))?`, "gi");
  const unq = (s: string) => (s.startsWith('"') ? s.slice(1, -1).replace(/""/g, '"') : s.toLowerCase());
  for (const m of text.matchAll(re)) {
    const parts = m[1].split(/\s*\.\s*/).map(unq);
    const rel = findRel(schema, parts.length === 2 ? parts[0] : null, parts[parts.length - 1]);
    if (!rel) continue;
    const alias = m[2] && !STOP.has(m[2].toLowerCase()) ? unq(m[2]) : undefined;
    found.push({ rel, alias });
  }
  return found;
}

function findRel(schema: Schema, ns: string | null, name: string) {
  if (ns) return schema.relations.find((r) => r.schema === ns && r.name === name);
  for (const p of schema.searchPath) {
    const r = schema.relations.find((x) => x.schema === p && x.name === name);
    if (r) return r;
  }
  return schema.relations.find((r) => r.name === name);
}

const relKind = (monaco: Monaco, r: Relation) =>
  r.kind === "view" || r.kind === "matview" ? monaco.languages.CompletionItemKind.Interface : monaco.languages.CompletionItemKind.Class;

let registered = false;
export function registerSqlCompletion(monaco: Monaco) {
  if (registered) return;
  registered = true;
  const K = monaco.languages.CompletionItemKind;
  monaco.languages.registerCompletionItemProvider("pgsql", {
    triggerCharacters: ["."],
    provideCompletionItems(model, position) {
      const schema = schemas.get(model.uri.toString());
      const word = model.getWordUntilPosition(position);
      const range = { startLineNumber: position.lineNumber, endLineNumber: position.lineNumber, startColumn: word.startColumn, endColumn: word.endColumn };
      const all = model.getValue();
      const offset = model.getOffsetAt(position);
      const stmt = splitSql(all).find((s) => offset >= s.start && offset <= s.end + 1);
      const stmtText = stmt?.text ?? "";
      const lineBefore = model.getLineContent(position.lineNumber).slice(0, word.startColumn - 1);
      const suggestions: M.languages.CompletionItem[] = [];

      // after "x." : columns of the table or alias x, or relations of schema x
      const dot = /("(?:[^"]|"")+"|[A-Za-z_][\w$]*)\s*\.\s*$/.exec(lineBefore);
      if (dot && schema) {
        const q = dot[1].startsWith('"') ? dot[1].slice(1, -1) : dot[1].toLowerCase();
        const tables = tablesIn(stmtText, schema);
        const hit = tables.find((t) => t.alias === q) ?? tables.find((t) => t.rel.name === q) ?? (findRel(schema, null, q) ? { rel: findRel(schema, null, q)! } : null);
        if (hit) {
          hit.rel.columns.forEach((c, i) =>
            suggestions.push({ label: { label: c.name, description: c.type }, kind: K.Field, insertText: ident(c.name), range, sortText: String(i).padStart(4, "0"), detail: `${c.type}${c.pk ? ", primary key" : ""}${c.notNull ? ", not null" : ""}` }),
          );
        }
        if (schema.schemas.includes(q)) {
          for (const r of schema.relations.filter((r) => r.schema === q))
            suggestions.push({ label: { label: r.name, description: r.kind }, kind: relKind(monaco, r), insertText: ident(r.name), range, detail: `${r.kind} ${r.schema}.${r.name}` });
          for (const f of schema.functions.filter((f) => f.schema === q))
            suggestions.push({ label: { label: f.name, description: `(${f.args})` }, kind: K.Function, insertText: ident(f.name), range, detail: `${f.kind} returning ${f.result}` });
        }
        return { suggestions };
      }

      if (schema) {
        // columns of the tables this statement uses come first
        const tables = tablesIn(stmtText, schema);
        const seen = new Set<string>();
        for (const t of tables)
          for (const c of t.rel.columns) {
            if (seen.has(c.name)) continue;
            seen.add(c.name);
            suggestions.push({ label: { label: c.name, description: `${t.alias ?? t.rel.name} · ${c.type}` }, kind: K.Field, insertText: ident(c.name), range, sortText: "0" + c.name, detail: `${t.rel.schema}.${t.rel.name}.${c.name} ${c.type}` });
          }
        for (const r of schema.relations)
          suggestions.push({
            label: { label: relName(r, schema.searchPath), description: r.kind },
            kind: relKind(monaco, r),
            insertText: relName(r, schema.searchPath),
            range,
            sortText: "1" + r.name,
            detail: `${r.kind} ${r.schema}.${r.name}`,
            documentation: r.columns.map((c) => `${c.name} ${c.type}`).join("\n"),
          });
        for (const s of schema.schemas) suggestions.push({ label: s, kind: K.Module, insertText: ident(s), range, sortText: "2" + s, detail: "schema" });
        for (const f of schema.functions)
          suggestions.push({
            label: { label: f.name, description: `(${f.args})` },
            kind: K.Function,
            insertText: (schema.searchPath.includes(f.schema) ? "" : ident(f.schema) + ".") + ident(f.name) + "($0)",
            insertTextRules: monaco.languages.CompletionItemInsertTextRule.InsertAsSnippet,
            range,
            sortText: "3" + f.name,
            detail: `${f.kind} ${f.schema}.${f.name}(${f.args}) → ${f.result}`,
          });
      }
      for (const f of FUNCS)
        suggestions.push({ label: f, kind: K.Function, insertText: f + "($0)", insertTextRules: monaco.languages.CompletionItemInsertTextRule.InsertAsSnippet, range, sortText: "4" + f });
      for (const k of KEYWORDS) suggestions.push({ label: k, kind: K.Keyword, insertText: k, range, sortText: "5" + k });
      return { suggestions };
    },
  });

  // Format Document (Shift+Alt+F) and Format Selection, with sql-formatter loaded on first use
  const fmt = async (text: string) => {
    const { format } = await import("sql-formatter");
    return format(text, { language: "postgresql", keywordCase: "preserve", tabWidth: 2 });
  };
  monaco.languages.registerDocumentFormattingEditProvider("pgsql", {
    async provideDocumentFormattingEdits(model) {
      try {
        return [{ range: model.getFullModelRange(), text: await fmt(model.getValue()) }];
      } catch {
        return [];
      }
    },
  });
  monaco.languages.registerDocumentRangeFormattingEditProvider("pgsql", {
    async provideDocumentRangeFormattingEdits(model, range) {
      try {
        return [{ range, text: await fmt(model.getValueInRange(range)) }];
      } catch {
        return [];
      }
    },
  });
}
