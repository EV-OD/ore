/**
 * A small ⌘P command palette for the IDE (the old app used cmdk): type to
 * filter, ↑/↓ to move, ↵ to pick. Groups keep their order; items match when
 * every word of the query appears in their label or keywords.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { cn } from "@/lib/utils";

export type PaletteItem = {
  id: string;
  label: React.ReactNode;
  /** text to match; defaults to label when it is a string */
  keywords?: string;
  shortcut?: string;
  icon?: React.ReactNode;
  onSelect: () => void;
};
export type PaletteGroup = { heading: string; items: PaletteItem[] };

export function CommandPalette({
  open, onOpenChange, title, description, placeholder, groups,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  placeholder: string;
  groups: PaletteGroup[];
}) {
  const [q, setQ] = useState("");
  const [active, setActive] = useState(0);
  const list = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (open) {
      setQ("");
      setActive(0);
    }
  }, [open]);

  const shown = useMemo(() => {
    const words = q.toLowerCase().split(/\s+/).filter(Boolean);
    return groups
      .map((g) => ({
        ...g,
        items: g.items.filter((it) => {
          const text = (it.keywords ?? (typeof it.label === "string" ? it.label : it.id)).toLowerCase();
          return words.every((w) => text.includes(w));
        }),
      }))
      .filter((g) => g.items.length);
  }, [groups, q]);
  const flat = shown.flatMap((g) => g.items);

  useEffect(() => {
    list.current?.querySelector(`[data-index="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [active]);

  const pick = (it: PaletteItem | undefined) => {
    if (!it) return;
    onOpenChange(false);
    it.onSelect();
  };

  let i = -1;
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="top-[20%] translate-y-0 gap-0 overflow-hidden p-0 sm:max-w-lg" showCloseButton={false}>
        <DialogTitle className="sr-only">{title}</DialogTitle>
        <DialogDescription className="sr-only">{description}</DialogDescription>
        <input
          autoFocus
          className="h-11 w-full border-b bg-transparent px-3 text-sm outline-none placeholder:text-muted-foreground"
          placeholder={placeholder}
          value={q}
          role="combobox"
          aria-expanded
          aria-controls="ide-palette-list"
          aria-activedescendant={flat[active] ? `ide-palette-${active}` : undefined}
          onInput={(e) => {
            setQ((e.target as HTMLInputElement).value);
            setActive(0);
          }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") {
              e.preventDefault();
              setActive((a) => Math.min(a + 1, flat.length - 1));
            } else if (e.key === "ArrowUp") {
              e.preventDefault();
              setActive((a) => Math.max(a - 1, 0));
            } else if (e.key === "Enter") {
              e.preventDefault();
              pick(flat[active]);
            }
          }}
        />
        <div ref={list} id="ide-palette-list" role="listbox" className="max-h-80 overflow-y-auto p-1">
          {flat.length === 0 && <p className="py-6 text-center text-sm text-muted-foreground">Nothing matches.</p>}
          {shown.map((g) => (
            <div key={g.heading} role="group" aria-label={g.heading}>
              <div className="px-2 pt-2 pb-1 text-xs font-medium text-muted-foreground">{g.heading}</div>
              {g.items.map((it) => {
                const n = ++i;
                return (
                  <div
                    key={it.id}
                    id={`ide-palette-${n}`}
                    data-index={n}
                    role="option"
                    aria-selected={n === active}
                    className={cn(
                      "flex cursor-default items-center gap-2 rounded-md px-2 py-1.5 text-sm [&_svg]:size-4 [&_svg]:shrink-0 [&_svg]:text-muted-foreground",
                      n === active && "bg-accent text-accent-foreground",
                    )}
                    onMouseMove={() => n !== active && setActive(n)}
                    onClick={() => pick(it)}
                  >
                    {it.icon}
                    <span className="min-w-0 flex-1 truncate">{it.label}</span>
                    {it.shortcut && <span className="ml-auto text-xs text-muted-foreground">{it.shortcut}</span>}
                  </div>
                );
              })}
            </div>
          ))}
        </div>
      </DialogContent>
    </Dialog>
  );
}
