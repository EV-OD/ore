import Link from "next/link";
import { DocsLayout } from "fumadocs-ui/layouts/docs";
import { source } from "@/lib/source";
import { Logo } from "@/components/logo";

export default function Layout({ children }: LayoutProps<"/docs">) {
  return (
    <DocsLayout
      tree={source.getPageTree()}
      nav={{ title: <Logo /> }}
      githubUrl="https://github.com/EV-OD/ore"
      links={[{ text: "Open Ore Hub", url: "/app" }]}
      sidebar={{ footer: <Link href="/app" className="text-sm text-fd-muted-foreground hover:text-fd-foreground">Back to the app</Link> }}
    >
      {children}
    </DocsLayout>
  );
}
