import { Shell } from "@/components/app/shell";

export default function SiteLayout({ children }: LayoutProps<"/app">) {
  return <Shell>{children}</Shell>;
}
