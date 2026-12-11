export function bytes(n: number) {
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) {
    n /= 1024;
    i++;
  }
  return `${n.toFixed(i ? 1 : 0)} ${u[i]}`;
}
export const num = (n: number) => new Intl.NumberFormat("en").format(n);
export function ago(d: Date | string | number) {
  const s = (Date.now() - new Date(d).getTime()) / 1000;
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return new Date(d).toLocaleDateString("en", { month: "short", day: "numeric", year: "numeric" });
}
/** nanoseconds since the epoch -> local time with milliseconds */
export function nsTime(ns: number) {
  const d = new Date(ns / 1e6);
  return d.toLocaleString("en", { month: "short", day: "2-digit", hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false }) + "." + String(d.getMilliseconds()).padStart(3, "0");
}
