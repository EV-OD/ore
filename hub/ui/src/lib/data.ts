import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "./api";

/** Bumped by refresh(): every useData re-fetches (the old router.refresh()). */
let version = 0;
const listeners = new Set<() => void>();
export function refresh() {
  version++;
  listeners.forEach((l) => l());
}

export type Data<T> = { data: T | undefined; error: string | null; loading: boolean; reload: () => void };

/** GET path as JSON; reloads after refresh(), and when path changes. null path = skip. */
export function useData<T>(path: string | null): Data<T> {
  const [state, setState] = useState<{ data?: T; error: string | null; loading: boolean; for?: string }>({ error: null, loading: !!path });
  const [v, setV] = useState(version);
  const seq = useRef(0);
  useEffect(() => {
    const l = () => setV(version);
    listeners.add(l);
    return () => void listeners.delete(l);
  }, []);
  const load = useCallback(() => {
    if (!path) return;
    const n = ++seq.current;
    setState((s) => ({ ...s, loading: true }));
    api<T>("GET", path).then(
      (data) => n === seq.current && setState({ data, error: null, loading: false, for: path }),
      (e: Error) => n === seq.current && setState((s) => ({ data: s.for === path ? s.data : undefined, error: e.message, loading: false, for: path })),
    );
  }, [path]);
  useEffect(load, [load, v]);
  return { data: state.for === path ? state.data : undefined, error: state.error, loading: state.loading, reload: load };
}
