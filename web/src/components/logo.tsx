import { cn } from "@/lib/utils";

/** A cut crystal: the "ore" mark. */
export function Logo({ className, withName = true }: { className?: string; withName?: boolean }) {
  return (
    <span className={cn("inline-flex items-center gap-2 font-semibold tracking-tight", className)}>
      <svg viewBox="0 0 32 32" className="size-6" aria-hidden>
        <path d="M16 2 27 9.5v13L16 30 5 22.5v-13z" className="fill-primary" />
        <path d="M16 2v28M5 9.5 16 16l11-6.5M16 16 5 22.5M16 16l11 6.5" className="stroke-primary-foreground/45" strokeWidth="1.2" fill="none" />
        <path d="M16 2 27 9.5 16 16 5 9.5z" className="fill-primary-foreground/20" />
      </svg>
      {withName && <span>Ore Hub</span>}
    </span>
  );
}
