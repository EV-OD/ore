import { useMemo, useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { cn } from "@/lib/utils";
import type { StmtResult } from "./api";

type Node = Record<string, unknown> & { "Node Type": string; Plans?: Node[] };
type Plan = { Plan: Node; "Planning Time"?: number; "Execution Time"?: number; Triggers?: unknown[] };

/** the EXPLAIN (FORMAT JSON) document in a result, if it is one */
export function planOf(r: StmtResult | undefined): Plan | null {
  if (!r || r.fields.length !== 1 || r.fields[0].name !== "QUERY PLAN" || r.rows.length !== 1) return null;
  let v = r.rows[0][0];
  if (typeof v === "string") {
    try {
      v = JSON.parse(v);
    } catch {
      return null;
    }
  }
  const doc = Array.isArray(v) ? v[0] : null;
  return doc && typeof doc === "object" && "Plan" in doc ? (doc as Plan) : null;
}

const num = (x: unknown) => (typeof x === "number" ? x : 0);
const ms = (x: number) => (x >= 1000 ? `${(x / 1000).toFixed(2)} s` : `${x.toFixed(x < 10 ? 3 : 1)} ms`);

/** time spent in the node itself: its total (× loops) minus its children's */
function selfTime(n: Node): number {
  const total = num(n["Actual Total Time"]) * Math.max(1, num(n["Actual Loops"]));
  const kids = (n.Plans ?? []).reduce((a, k) => a + num(k["Actual Total Time"]) * Math.max(1, num(k["Actual Loops"])), 0);
  return Math.max(0, total - kids);
}

function label(n: Node) {
  const parts = [n["Node Type"]];
  if (n["Join Type"] && String(n["Node Type"]).includes("Join")) parts[0] = `${n["Join Type"]} ${n["Node Type"]}`;
  if (n["Relation Name"]) parts.push(`on ${n["Schema"] ? n["Schema"] + "." : ""}${n["Relation Name"]}${n["Alias"] && n["Alias"] !== n["Relation Name"] ? ` ${n["Alias"]}` : ""}`);
  if (n["Index Name"]) parts.push(`using ${n["Index Name"]}`);
  if (n["CTE Name"]) parts.push(`CTE ${n["CTE Name"]}`);
  if (n["Function Name"]) parts.push(`${n["Function Name"]}()`);
  return parts.join(" ");
}

const DETAIL_KEYS = ["Filter", "Index Cond", "Recheck Cond", "Hash Cond", "Merge Cond", "Join Filter", "Sort Key", "Group Key", "Output", "Rows Removed by Filter", "Rows Removed by Join Filter", "Sort Method", "Sort Space Used", "Workers Planned", "Workers Launched", "Shared Hit Blocks", "Shared Read Blocks", "Heap Fetches", "Peak Memory Usage", "Strategy", "Partial Mode"];

export function PlanView({ plan }: { plan: Plan }) {
  const analyzed = "Actual Total Time" in plan.Plan;
  const total = useMemo(() => {
    let t = 0;
    const walk = (n: Node) => {
      t += selfTime(n);
      n.Plans?.forEach(walk);
    };
    walk(plan.Plan);
    return t || 1;
  }, [plan]);
  return (
    <div className="min-h-0 flex-1 overflow-auto p-3 text-xs">
      <div className="mb-3 flex flex-wrap gap-x-5 gap-y-1 text-muted-foreground">
        <span>Estimated cost {num(plan.Plan["Total Cost"]).toLocaleString()}</span>
        {plan["Planning Time"] !== undefined && <span>Planning {ms(plan["Planning Time"])}</span>}
        {plan["Execution Time"] !== undefined && <span className="font-medium text-foreground">Execution {ms(plan["Execution Time"])}</span>}
        {!analyzed && <span>Estimates only; use Explain analyze to run the query and measure it.</span>}
      </div>
      <PlanNode n={plan.Plan} depth={0} total={total} analyzed={analyzed} />
    </div>
  );
}

function PlanNode({ n, depth, total, analyzed }: { n: Node; depth: number; total: number; analyzed: boolean }) {
  const [open, setOpen] = useState(true);
  const [more, setMore] = useState(false);
  const self = selfTime(n);
  const share = analyzed ? self / total : 0;
  const est = num(n["Plan Rows"]);
  const actual = num(n["Actual Rows"]) * Math.max(1, num(n["Actual Loops"]));
  const off = analyzed && est > 0 && actual > 0 ? Math.max(est / actual, actual / est) : 1;
  const details = DETAIL_KEYS.filter((k) => n[k] !== undefined);
  return (
    <div style={{ marginLeft: depth ? 18 : 0 }} className={cn(depth > 0 && "border-l pl-2")}>
      <div className={cn("relative my-1 overflow-hidden rounded-md border bg-card px-2 py-1.5", share > 0.3 && "border-[#d9822b]")}>
        {analyzed && <div className="absolute inset-y-0 left-0 bg-[#d9822b]/12" style={{ width: `${Math.min(100, share * 100)}%` }} />}
        <div className="relative flex flex-wrap items-center gap-x-3 gap-y-0.5">
          {n.Plans?.length ? (
            <button onClick={() => setOpen(!open)} aria-label={open ? "Collapse" : "Expand"} className="-ml-1 text-muted-foreground">
              {open ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
            </button>
          ) : null}
          <button className="font-mono font-semibold hover:underline" onClick={() => setMore(!more)}>
            {label(n)}
          </button>
          <span className="text-muted-foreground">cost {num(n["Startup Cost"]).toFixed(2)}..{num(n["Total Cost"]).toFixed(2)}</span>
          <span className="text-muted-foreground">
            rows {est.toLocaleString()}
            {analyzed && (
              <>
                {" "}→ <span className={cn(off >= 10 && "font-semibold text-[#c0392b] dark:text-[#f08a73]")}>{actual.toLocaleString()}</span>
                {off >= 10 && <span title="The planner's row estimate is off by 10× or more; ANALYZE the table or check statistics."> ({Math.round(off)}× off)</span>}
              </>
            )}
          </span>
          {analyzed && (
            <span className={cn(share > 0.3 ? "font-semibold text-[#b5651d] dark:text-[#e0a15a]" : "text-muted-foreground")}>
              {ms(self)} self ({(share * 100).toFixed(0)}%)
              {num(n["Actual Loops"]) > 1 ? ` · ${num(n["Actual Loops"]).toLocaleString()} loops` : ""}
            </span>
          )}
        </div>
        {(more || depth === 0) && details.length > 0 && (
          <dl className="relative mt-1 grid grid-cols-[max-content_1fr] gap-x-3 font-mono text-[11px] text-muted-foreground">
            {details.map((k) => (
              <div key={k} className="contents">
                <dt>{k}</dt>
                <dd className="break-all text-foreground/80">{Array.isArray(n[k]) ? (n[k] as unknown[]).join(", ") : String(n[k])}</dd>
              </div>
            ))}
          </dl>
        )}
      </div>
      {open && n.Plans?.map((k, i) => <PlanNode key={i} n={k} depth={depth + 1} total={total} analyzed={analyzed} />)}
    </div>
  );
}
