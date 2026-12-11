import { notFound } from "next/navigation";
import { orgContext } from "@/server/session";
import { listFiles } from "@/server/actions/workspace";
import { oreExamples, oreLibrary } from "@/server/ore-lib";
import { PageHeader } from "@/components/app/page-header";
import { OreIde } from "@/components/editor/ide";
import { getEngineInfo } from "@/server/engine";

export const metadata = { title: "Ore IDE" };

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

export default async function IdePage(props: PageProps<"/app/o/[slug]/ide">) {
  const { slug } = await props.params;
  const ctx = await orgContext(slug);
  if (!ctx.can("ore", "run")) notFound();
  const [files, lib, examples, engine] = await Promise.all([listFiles(slug), oreLibrary(), oreExamples(), getEngineInfo()]);
  return (
    <div className="flex h-svh flex-col">
      <PageHeader title="Ore IDE" description={`${ctx.org.name} workspace · ${files.length || 1} file${files.length === 1 ? "" : "s"}`} />
      <OreIde
        slug={slug}
        initialFiles={files.length ? files.map((f) => ({ path: f.path, content: f.content })) : [{ path: "main.ore", content: STARTER }]}
        lib={lib}
        examples={examples}
        targets={engine.targets}
      />
    </div>
  );
}
