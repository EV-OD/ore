import { useMemo } from "react";
import { useData } from "@/lib/data";
import { useOrg } from "@/lib/session";
import { Loading } from "@/components/app/kit";
import { PageHeader } from "@/components/app/page-header";
import { OreIde, type File } from "@/components/editor/ide";
import type { LibFn } from "@/components/editor/ore-language";

const STARTER = `// main.ore — your organization's workspace. Files save as you type.
//   Run (⌘↵ or F5) builds for the target on the right and runs it in a sandbox.
//   Assembly (⌘⇧A) shows the instructions; click a line to jump between them.

import "std/io.ore";

fn square(x: u64) -> u64 {
    return x * x;
}

fn main() -> u64 {
    puts("squares:");
    for i in 1..8 {
        putc(' ');
        put_dec(square(i));
    }
    putc('\\n');
    return 0;
}
`;

type IdeData = {
  files: File[];
  lib: LibFn[];
  examples: File[];
  engine: { host?: string; targets: string[]; defaultTarget?: string; sandbox?: string };
  engineError: string | null;
};

export default function IdePage() {
  const { org, can } = useOrg();
  const allowed = can("ore", "run");
  const d = useData<IdeData>(allowed ? `/o/${org.slug}/ide` : null);
  const files = d.data?.files ?? [];
  // the IDE keeps its own copy of the files: hand it the first load only
  const initial = useMemo(
    () => (d.data ? (files.length ? files.map((f) => ({ path: f.path, content: f.content })) : [{ path: "main.ore", content: STARTER }]) : null),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [!!d.data],
  );

  if (!allowed) {
    return (
      <>
        <PageHeader title="Ore IDE" />
        <div className="p-6 text-sm text-muted-foreground">Your role can't run Ore programs in {org.name}.</div>
      </>
    );
  }
  if (!d.data || !initial) return <Loading error={d.error} />;
  const { lib, examples, engine, engineError } = d.data;
  const n = initial.length;
  return (
    <div className="flex h-svh flex-col">
      <PageHeader title="Ore IDE" description={`${org.name} workspace · ${n} file${n === 1 ? "" : "s"}`} />
      {engineError && (
        <div className="border-b bg-destructive/10 px-4 py-1.5 text-xs text-destructive" role="alert">
          The Ore engine is unavailable: {engineError}
        </div>
      )}
      <OreIde
        key={org.slug}
        slug={org.slug}
        initialFiles={initial}
        fresh={files.length === 0}
        lib={lib}
        examples={examples}
        targets={engine.targets ?? []}
        defaultTarget={engine.defaultTarget}
      />
    </div>
  );
}
