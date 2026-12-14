import { useMemo, useState } from "react";
import { ChevronDown, ChevronRight, Eye, FunctionSquare, KeyRound, Layers, MoreHorizontal, RefreshCw, Search, Table2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";
import { ident, relName, type Relation, type Schema } from "./api";

const KIND_ICON = { table: Table2, partitioned: Table2, foreign: Table2, view: Eye, matview: Layers } as const;

function size(b: number) {
  if (b <= 0) return "";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (b >= 1024 && i < u.length - 1) {
    b /= 1024;
    i++;
  }
  return `${b.toFixed(b < 10 && i ? 1 : 0)} ${u[i]}`;
}

export type TreeActions = {
  insert: (text: string) => void;
  /** appends a statement to the editor and runs it */
  run: (sql: string) => void;
};

export function SchemaTree({ schema, loading, error, reload, actions }: { schema?: Schema; loading: boolean; error: string | null; reload: () => void; actions: TreeActions }) {
  const [q, setQ] = useState("");
  const [open, setOpen] = useState<Record<string, boolean>>({});
  const query = q.trim().toLowerCase();

  const groups = useMemo(() => {
    if (!schema) return [];
    return schema.schemas
      .map((s) => {
        const rels = schema.relations.filter((r) => r.schema === s && (!query || r.name.toLowerCase().includes(query) || r.columns.some((c) => c.name.toLowerCase().includes(query))));
        const funcs = schema.functions.filter((f) => f.schema === s && (!query || f.name.toLowerCase().includes(query)));
        return { name: s, rels, funcs };
      })
      .filter((g) => !query || g.rels.length || g.funcs.length);
  }, [schema, query]);

  // the first search-path schema starts open
  const isOpen = (key: string, dflt = false) => open[key] ?? (dflt || (!!query && !key.includes("/col:")));
  const toggle = (key: string, dflt = false) => setOpen((o) => ({ ...o, [key]: !(o[key] ?? (dflt || !!query)) }));

  return (
    <div className="flex h-full flex-col text-xs">
      <div className="flex items-center gap-1 border-b px-2 py-1.5">
        <div className="relative min-w-0 flex-1">
          <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <input
            value={q}
            onChange={(e) => setQ(e.target.value)}
            placeholder="Find tables, columns…"
            aria-label="Find in schema"
            className="h-7 w-full rounded-md border bg-background pr-2 pl-7 outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          />
        </div>
        <Button size="icon-sm" variant="ghost" onClick={reload} disabled={loading} aria-label="Reload schema" title="Reload schema">
          <RefreshCw className={cn(loading && "animate-spin")} />
        </Button>
      </div>
      <div className="min-h-0 flex-1 overflow-auto py-1">
        {error && <p className="px-3 py-2 text-destructive">{error}</p>}
        {!schema && !error && <p className="px-3 py-2 text-muted-foreground">Loading schema…</p>}
        {schema && groups.length === 0 && <p className="px-3 py-2 text-muted-foreground">{query ? "Nothing matches." : "No schemas you can see."}</p>}
        {groups.map((g) => {
          const key = `s:${g.name}`;
          const dflt = schema!.searchPath[0] === g.name;
          return (
            <div key={g.name}>
              <Row depth={0} open={isOpen(key, dflt)} onToggle={() => toggle(key, dflt)} onDoubleClick={() => actions.insert(ident(g.name))}>
                <span className="font-medium">{g.name}</span>
                <span className="ml-auto pr-2 text-muted-foreground">{g.rels.length}</span>
              </Row>
              {isOpen(key, dflt) && (
                <>
                  {g.rels.map((r) => (
                    <RelationRow key={r.name} r={r} schema={schema!} query={query} open={isOpen(`${key}/r:${r.name}`)} toggle={() => toggle(`${key}/r:${r.name}`)} actions={actions} />
                  ))}
                  {g.funcs.length > 0 && (
                    <>
                      <Row depth={1} open={isOpen(`${key}/fn`)} onToggle={() => toggle(`${key}/fn`)}>
                        <FunctionSquare className="size-3.5 text-muted-foreground" />
                        <span>functions</span>
                        <span className="ml-auto pr-2 text-muted-foreground">{g.funcs.length}</span>
                      </Row>
                      {isOpen(`${key}/fn`) &&
                        g.funcs.map((f, i) => (
                          <Row key={i} depth={2} title={`${f.kind} ${f.schema}.${f.name}(${f.args}) → ${f.result}`} onClick={() => actions.insert(`${relName(f, schema!.searchPath)}(`)}>
                            <span className="truncate font-mono">
                              {f.name}
                              <span className="text-muted-foreground">({f.args})</span>
                            </span>
                          </Row>
                        ))}
                    </>
                  )}
                </>
              )}
            </div>
          );
        })}
        {schema?.truncated && <p className="px-3 py-2 text-muted-foreground">Showing the first 5,000 tables and views.</p>}
      </div>
    </div>
  );
}

/** columns with defaults and comments, like psql's \d+ */
const describe = (r: Relation) => {
  const reg = `'${(ident(r.schema) + "." + ident(r.name)).replace(/'/g, "''")}'::regclass`;
  return `select a.attname as column, format_type(a.atttypid, a.atttypmod) as type, not a.attnotnull as nullable,
  pg_get_expr(d.adbin, d.adrelid) as default, col_description(a.attrelid, a.attnum) as comment
from pg_attribute a left join pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum
where a.attrelid = ${reg} and a.attnum > 0 and not a.attisdropped
order by a.attnum;`;
};

function RelationRow({ r, schema, query, open, toggle, actions }: { r: Relation; schema: Schema; query: string; open: boolean; toggle: () => void; actions: TreeActions }) {
  const Icon = KIND_ICON[r.kind];
  const name = relName(r, schema.searchPath);
  const cols = query && !r.name.toLowerCase().includes(query) ? r.columns.filter((c) => c.name.toLowerCase().includes(query)) : r.columns;
  return (
    <>
      <Row depth={1} open={open} onToggle={toggle} onDoubleClick={() => actions.insert(name)} title={`${r.kind} ${r.schema}.${r.name}${r.comment ? `\n${r.comment}` : ""}`}>
        <Icon className={cn("size-3.5 shrink-0", r.kind === "view" || r.kind === "matview" ? "text-[#6C5A8E] dark:text-[#B6A3DA]" : "text-[#3D6A8C] dark:text-[#86B6DA]")} />
        <span className="truncate font-mono">{r.name}</span>
        <span className="ml-auto shrink-0 text-muted-foreground tabular-nums" title="planner's estimate">
          {r.rows >= 0 ? `~${r.rows >= 10000 ? `${Math.round(r.rows / 1000).toLocaleString()}k` : r.rows.toLocaleString()}` : ""}
        </span>
        <DropdownMenu>
          <DropdownMenuTrigger
            render={<button className="invisible rounded p-0.5 group-hover:visible hover:bg-accent data-[popup-open]:visible" aria-label={`Actions for ${r.name}`} />}
            onClick={(e: React.MouseEvent) => e.stopPropagation()}
          >
            <MoreHorizontal className="size-3.5" />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" className="min-w-52">
            <DropdownMenuItem onClick={() => actions.run(`select * from ${name} limit 100;`)}>Select first 100 rows</DropdownMenuItem>
            <DropdownMenuItem onClick={() => actions.run(`select count(*) from ${name};`)}>Count rows</DropdownMenuItem>
            <DropdownMenuItem onClick={() => actions.insert(`select ${r.columns.map((c) => ident(c.name)).join(", ")}\nfrom ${name}`)}>Insert SELECT with all columns</DropdownMenuItem>
            <DropdownMenuItem onClick={() => actions.insert(name)}>Insert name</DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem onClick={() => actions.run(describe(r))}>Describe columns</DropdownMenuItem>
            {r.indexes.length > 0 && <DropdownMenuItem onClick={() => actions.insert(r.indexes.map((i) => i + ";").join("\n"))}>Insert index definitions</DropdownMenuItem>}
          </DropdownMenuContent>
        </DropdownMenu>
      </Row>
      {open && (
        <>
          {cols.map((c) => (
            <Row key={c.name} depth={2} onClick={() => actions.insert(ident(c.name))} title={`${c.name} ${c.type}${c.notNull ? " not null" : ""}${c.default ? ` default ${c.default}` : ""}`}>
              {c.pk ? <KeyRound className="size-3 shrink-0 text-[#b5651d]" /> : <span className="size-3 shrink-0" />}
              <span className="truncate font-mono">{c.name}</span>
              <span className="ml-auto truncate pr-2 font-mono text-muted-foreground">{c.type}</span>
            </Row>
          ))}
          {r.bytes > 0 && !query && (
            <p className="py-0.5 pr-2 text-muted-foreground" style={{ paddingLeft: 52 }}>
              {size(r.bytes)} on disk · {r.indexes.length} index{r.indexes.length === 1 ? "" : "es"}
            </p>
          )}
        </>
      )}
    </>
  );
}

function Row({
  depth, open, onToggle, onClick, onDoubleClick, title, children,
}: {
  depth: number;
  open?: boolean;
  onToggle?: () => void;
  onClick?: () => void;
  onDoubleClick?: () => void;
  title?: string;
  children: React.ReactNode;
}) {
  return (
    <div
      role="treeitem"
      aria-expanded={onToggle ? open : undefined}
      title={title}
      className="group flex h-6 cursor-default items-center gap-1.5 rounded-sm pr-1 hover:bg-accent/60"
      style={{ paddingLeft: 6 + depth * 14 }}
      onClick={onClick ?? onToggle}
      onDoubleClick={onDoubleClick}
    >
      {onToggle ? (
        open ? <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" /> : <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" />
      ) : (
        <span className="w-3.5 shrink-0" />
      )}
      {children}
    </div>
  );
}
