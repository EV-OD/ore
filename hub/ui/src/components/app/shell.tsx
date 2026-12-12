import { useMemo, type ReactNode as ComponentChildren } from "react";
import { useParams } from "wouter";
import { SidebarInset, SidebarProvider } from "@/components/ui/sidebar";
import { AppSidebar } from "./app-sidebar";
import { Loading } from "./kit";
import { useData } from "@/lib/data";
import { MeContext, OrgContext, type Me, type OrgCtx } from "@/lib/session";
import type { Perms } from "@/lib/types";

const sidebarOpen = () => !document.cookie.split("; ").includes("sidebar_state=false");

/** Signed-in pages: loads /api/me (a 401 goes to /login) and draws the sidebar. */
function Frame({ children, current }: { children: ComponentChildren; current?: { slug: string; name: string; perms: Perms; role: string } }) {
  const me = useData<Me>("/me");
  if (!me.data) return <Loading error={me.error} />;
  return (
    <MeContext.Provider value={me.data}>
      <SidebarProvider defaultOpen={sidebarOpen()}>
        <AppSidebar
          orgs={me.data.orgs}
          current={current}
          user={{ name: me.data.user.name, email: me.data.user.email }}
          superadmin={me.data.user.superadmin}
        />
        <SidebarInset className="min-w-0">{children}</SidebarInset>
      </SidebarProvider>
    </MeContext.Provider>
  );
}

export function AppLayout({ children }: { children: ComponentChildren }) {
  return <Frame>{children}</Frame>;
}

type OrgData = Omit<OrgCtx, "can">;

/** /app/o/:slug pages: the organization and my permissions in it. */
export function OrgLayout({ children }: { children: ComponentChildren }) {
  const { slug } = useParams<{ slug: string }>();
  const o = useData<OrgData>(`/o/${slug}`);
  const ctx = useMemo<OrgCtx | null>(
    () => (o.data ? { ...o.data, can: (r: string, a: string) => !!o.data!.perms[r]?.includes(a) } : null),
    [o.data],
  );
  if (!ctx) return <Loading error={o.error} />;
  return (
    <Frame current={{ slug, name: ctx.org.name, perms: ctx.perms, role: ctx.role }}>
      <OrgContext.Provider value={ctx}>{children}</OrgContext.Provider>
    </Frame>
  );
}
