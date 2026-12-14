import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowDown, ArrowUp, ChevronLeft, ChevronRight, Copy, Download, Rows3, Search, Table2, X } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";
import type { StmtResult } from "./api";

const ROW_H = 26;
const NUMERIC = new Set(["int2", "int4", "int8", "numeric", "float4", "float8", "oid", "money"]);

/** a cell as text: NULL stays null, JSON as JSON */
export const text = (v: unknown): string | null => (v === null || v === undefined ? null : typeof v === "object" ? JSON.stringify(v) : String(v));

function csvCell(v: unknown) {
  const s = text(v);
  if (s === null) return "";
  return /[",\n\r]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
}

function download(name: string, body: string, type: string) {
  const url = URL.createObjectURL(new Blob([body], { type }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

async function copy(s: string, what: string) {
  try {
    await navigator.clipboard.writeText(s);
    toast.success(`Copied ${what}`);
  } catch {
    toast.error("The browser did not allow copying");
  }
}

export function ResultGrid({ r, name }: { r: StmtResult; name: string }) {
  const [sort, setSort] = useState<{ col: number; desc: boolean } | null>(null);
  const [filter, setFilter] = useState("");
  const [sel, setSel] = useState<{ row: number; col: number } | null>(null);
  const [record, setRecord] = useState<number | null>(null);
  const [scroll, setScroll] = useState(0);
  const [height, setHeight] = useState(400);
  const box = useRef<HTMLDivElement>(null);

  useEffect(() => {
    setSort(null);
    setFilter("");
    setSel(null);
    setRecord(null);
    box.current?.scrollTo({ top: 0 });
  }, [r]);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const o = new ResizeObserver(() => setHeight(el.clientHeight));
    o.observe(el);
    return () => o.disconnect();
  }, []);

  const numeric = r.fields.map((f) => NUMERIC.has(f.typeName));
  // indexes of the rows shown, filtered and sorted
  const order = useMemo(() => {
    let idx = r.rows.map((_, i) => i);
    const f = filter.trim().toLowerCase();
    if (f) idx = idx.filter((i) => r.rows[i].some((v) => (text(v) ?? "null").toLowerCase().includes(f)));
    if (sort) {
      const { col, desc } = sort;
      const num = numeric[col];
      idx.sort((a, b) => {
        const x = r.rows[a][col];
        const y = r.rows[b][col];
        if (x === null || y === null) return x === y ? 0 : x === null ? 1 : -1; // NULLs last
        const c = num ? Number(x) - Number(y) : String(text(x)).localeCompare(String(text(y)), undefined, { numeric: true });
        return desc ? -c : c;
      });
    }
    return idx;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [r, filter, sort]);

  // column widths from the header and the first rows
  const widths = useMemo(
    () =>
      r.fields.map((f, c) => {
        let n = Math.max(f.name.length + 2, f.typeName.length);
        for (const row of r.rows.slice(0, 200)) n = Math.max(n, Math.min(48, (text(row[c]) ?? "NULL").length));
        return Math.min(420, Math.max(64, n * 7.6 + 26));
      }),
    [r],
  );

  if (!r.fields.length) {
    return (
      <p className="p-4 font-mono text-sm">
        {r.command} {r.rowCount ?? ""} <span className="text-muted-foreground">· {r.ms} ms</span>
      </p>
    );
  }

  const first = Math.max(0, Math.floor(scroll / ROW_H) - 8);
  const last = Math.min(order.length, Math.ceil((scroll + height) / ROW_H) + 8);
  const shown = order.slice(first, last);
  const total = widths.reduce((a, b) => a + b, 0) + 56;

  const asRows = () => order.map((i) => r.rows[i]);
  const tsv = () => [r.fields.map((f) => f.name).join("\t"), ...asRows().map((row) => row.map((v) => text(v) ?? "").join("\t"))].join("\n");
  const csv = () => [r.fields.map((f) => csvCell(f.name)).join(","), ...asRows().map((row) => row.map(csvCell).join(","))].join("\r\n");
  const json = () => JSON.stringify(asRows().map((row) => Object.fromEntries(r.fields.map((f, i) => [f.name, row[i]]))), null, 2);

  const onKey = (e: React.KeyboardEvent) => {
    if (!sel) return;
    if ((e.metaKey || e.ctrlKey) && e.key === "c") {
      e.preventDefault();
      void copy(text(r.rows[order[sel.row]][sel.col]) ?? "", "the value");
      return;
    }
    const moves: Record<string, [number, number]> = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] };
    const m = moves[e.key];
    if (m) {
      e.preventDefault();
      const row = Math.max(0, Math.min(order.length - 1, sel.row + m[0]));
      const col = Math.max(0, Math.min(r.fields.length - 1, sel.col + m[1]));
      setSel({ row, col });
      const el = box.current!;
      const y = row * ROW_H;
      if (y < el.scrollTop) el.scrollTop = y;
      else if (y + ROW_H * 2 > el.scrollTop + el.clientHeight) el.scrollTop = y + ROW_H * 2 - el.clientHeight;
    } else if (e.key === "Enter") {
      setRecord(sel.row);
    }
  };

  const countText =
    r.rowCount !== null
      ? `${r.rowCount.toLocaleString()} row${r.rowCount === 1 ? "" : "s"}`
      : `first ${r.rows.length.toLocaleString()} rows (there are more; raise the row limit or add LIMIT/WHERE)`;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex flex-wrap items-center gap-2 border-b px-3 py-1.5 text-xs">
        <div className="relative">
          <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <input
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder="Filter rows"
            aria-label="Filter rows"
            className="h-7 w-48 rounded-md border bg-background pr-2 pl-7 outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          />
        </div>
        <span className="text-muted-foreground">
          {filter ? `${order.length.toLocaleString()} of ` : ""}
          {countText} · {r.ms} ms
        </span>
        <div className="ml-auto flex items-center gap-1">
          <Button size="xs" variant={record !== null ? "secondary" : "ghost"} onClick={() => setRecord(record === null ? (sel?.row ?? 0) : null)} title="One row at a time, like psql's \x (Enter on a cell)">
            {record !== null ? <Table2 /> : <Rows3 />} {record !== null ? "Grid" : "Record"}
          </Button>
          <Button size="xs" variant="ghost" onClick={() => copy(tsv(), `${order.length} rows`)} title="Copy as tab-separated text (pastes into spreadsheets)">
            <Copy /> Copy
          </Button>
          <DropdownMenu>
            <DropdownMenuTrigger render={<Button size="xs" variant="ghost" />}>
              <Download /> Export
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuItem onClick={() => download(`${name}.csv`, csv(), "text/csv")}>CSV</DropdownMenuItem>
              <DropdownMenuItem onClick={() => download(`${name}.json`, json(), "application/json")}>JSON</DropdownMenuItem>
              <DropdownMenuItem onClick={() => download(`${name}.tsv`, tsv(), "text/tab-separated-values")}>TSV</DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </div>

      {record !== null && order.length > 0 ? (
        <RecordView r={r} order={order} at={Math.min(record, order.length - 1)} setAt={setRecord} />
      ) : (
        <div
          ref={box}
          tabIndex={0}
          onKeyDown={onKey}
          onScroll={(e) => setScroll((e.target as HTMLDivElement).scrollTop)}
          className="min-h-0 flex-1 overflow-auto outline-none"
        >
          <table className="border-separate border-spacing-0 font-mono text-xs" style={{ tableLayout: "fixed", width: total }}>
            <colgroup>
              <col style={{ width: 56 }} />
              {widths.map((w, i) => (
                <col key={i} style={{ width: w }} />
              ))}
            </colgroup>
            <thead className="sticky top-0 z-10 bg-muted">
              <tr>
                <th className="border-r border-b px-2 py-1 text-right font-normal text-muted-foreground">#</th>
                {r.fields.map((f, i) => (
                  <th
                    key={i}
                    className="cursor-pointer border-r border-b px-2 py-1 text-left font-semibold select-none hover:bg-accent"
                    onClick={() => setSort(sort?.col === i ? (sort.desc ? null : { col: i, desc: true }) : { col: i, desc: false })}
                    title={`${f.name} (${f.typeName}) — click to sort`}
                  >
                    <span className="flex items-center gap-1">
                      <span className="truncate">{f.name}</span>
                      {sort?.col === i && (sort.desc ? <ArrowDown className="size-3 shrink-0" /> : <ArrowUp className="size-3 shrink-0" />)}
                    </span>
                    <span className="block truncate text-[10px] font-normal text-muted-foreground">{f.typeName}</span>
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {first > 0 && (
                <tr style={{ height: first * ROW_H }}>
                  <td colSpan={r.fields.length + 1} />
                </tr>
              )}
              {shown.map((ri, k) => {
                const at = first + k;
                const row = r.rows[ri];
                return (
                  <tr key={ri} style={{ height: ROW_H }} className="hover:bg-accent/40">
                    <td className="border-r border-b px-2 text-right text-muted-foreground tabular-nums">{ri + 1}</td>
                    {row.map((v, c) => {
                      const s = text(v);
                      const active = sel?.row === at && sel.col === c;
                      return (
                        <td
                          key={c}
                          onClick={() => setSel({ row: at, col: c })}
                          onDoubleClick={() => setRecord(at)}
                          title={s ?? "NULL"}
                          className={cn(
                            "truncate border-r border-b px-2",
                            s === null && "text-muted-foreground/70 italic",
                            numeric[c] && "text-right tabular-nums",
                            typeof v === "boolean" && "text-[#3D6A8C] dark:text-[#86B6DA]",
                            active && "bg-primary/10 outline-2 -outline-offset-2 outline-primary",
                          )}
                        >
                          {s === null ? "NULL" : s.length > 300 ? s.slice(0, 300) + "…" : s}
                        </td>
                      );
                    })}
                  </tr>
                );
              })}
              {last < order.length && (
                <tr style={{ height: (order.length - last) * ROW_H }}>
                  <td colSpan={r.fields.length + 1} />
                </tr>
              )}
            </tbody>
          </table>
          {order.length === 0 && <p className="p-4 text-sm text-muted-foreground">{r.rows.length ? "No rows match the filter." : "No rows."}</p>}
        </div>
      )}
    </div>
  );
}

function RecordView({ r, order, at, setAt }: { r: StmtResult; order: number[]; at: number; setAt: (n: number | null) => void }) {
  const row = r.rows[order[at]];
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center gap-2 border-b px-3 py-1 text-xs">
        <Button size="icon-xs" variant="ghost" disabled={at === 0} onClick={() => setAt(at - 1)} aria-label="Previous row">
          <ChevronLeft />
        </Button>
        <span className="tabular-nums">
          Row {order[at] + 1} ({at + 1} of {order.length})
        </span>
        <Button size="icon-xs" variant="ghost" disabled={at >= order.length - 1} onClick={() => setAt(at + 1)} aria-label="Next row">
          <ChevronRight />
        </Button>
        <Button size="xs" variant="ghost" className="ml-auto" onClick={() => copy(JSON.stringify(Object.fromEntries(r.fields.map((f, i) => [f.name, row[i]])), null, 2), "the row as JSON")}>
          <Copy /> Copy row
        </Button>
        <Button size="icon-xs" variant="ghost" onClick={() => setAt(null)} aria-label="Back to the grid">
          <X />
        </Button>
      </div>
      <div className="min-h-0 flex-1 overflow-auto">
        <dl className="grid grid-cols-[minmax(8rem,max-content)_1fr] font-mono text-xs">
          {r.fields.map((f, i) => {
            const v = row[i];
            const s = text(v);
            const pretty = typeof v === "object" && v !== null ? JSON.stringify(v, null, 2) : s;
            return (
              <div key={i} className="contents">
                <dt className="border-b px-3 py-1.5 font-semibold">
                  {f.name}
                  <span className="block text-[10px] font-normal text-muted-foreground">{f.typeName}</span>
                </dt>
                <dd className={cn("group relative border-b px-3 py-1.5 break-all whitespace-pre-wrap", s === null && "text-muted-foreground/70 italic")}>
                  {pretty ?? "NULL"}
                  {s !== null && (
                    <button
                      className="absolute top-1 right-2 hidden rounded bg-muted px-1.5 py-0.5 text-[10px] group-hover:block"
                      onClick={() => copy(s, f.name)}
                    >
                      copy
                    </button>
                  )}
                </dd>
              </div>
            );
          })}
        </dl>
      </div>
    </div>
  );
}
