import { Link, usePathname, useRouter } from "@/lib/next";
import { useTheme } from "@/lib/theme";
import {
  Activity, BookOpen, Boxes, Check, ChevronsUpDown, Code2, Database, Gauge, Server, KeyRound, LogOut, Moon, ScrollText, Settings,
  Shield, Sun, SquareTerminal, UserRound, Users,
} from "lucide-react";
import {
  Sidebar, SidebarContent, SidebarFooter, SidebarGroup, SidebarGroupLabel, SidebarHeader, SidebarMenu, SidebarMenuButton,
  SidebarMenuItem, SidebarRail,
} from "@/components/ui/sidebar";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Avatar, AvatarFallback } from "@/components/ui/avatar";
import { Logo } from "@/components/logo";
import { api } from "@/lib/api";
import type { Perms } from "@/lib/types";

export type NavOrg = { slug: string; name: string };

const initials = (s: string) => s.split(/\s+/).map((w) => w[0]).join("").slice(0, 2).toUpperCase();

export function AppSidebar({
  orgs, current, user, superadmin,
}: {
  orgs: NavOrg[];
  current?: { slug: string; name: string; perms: Perms; role: string };
  user: { name: string; email: string };
  superadmin: boolean;
}) {
  const path = usePathname();
  const router = useRouter();
  const { resolvedTheme, setTheme } = useTheme();
  const has = (r: string, a?: string) => !!current?.perms[r] && (!a || current.perms[r]!.includes(a));
  const base = current ? `/app/o/${current.slug}` : "";
  const work = current
    ? [
        { href: base, label: "Overview", icon: Gauge, show: true },
        { href: `${base}/console`, label: "Console", icon: SquareTerminal, show: has("connection", "use") },
        { href: `${base}/logs`, label: "Logs", icon: ScrollText, show: has("logs", "read") },
        { href: `${base}/ide`, label: "Ore IDE", icon: Code2, show: has("ore", "run") },
      ]
    : [];
  const manage = current
    ? [
        { href: `${base}/environments`, label: "Environments", icon: Database, show: true },
        {
          href: `${base}/agents`, label: "Agents", icon: Server,
          show: has("agent", "create") || has("agent", "delete") || has("connection", "create") || has("connection", "update"),
        },
        { href: `${base}/members`, label: "Members", icon: Users, show: true },
        { href: `${base}/roles`, label: "Roles", icon: KeyRound, show: has("ac", "read") || has("ac", "create") },
        { href: `${base}/activity`, label: "Activity", icon: Activity, show: has("member", "update") || has("organization", "update") },
        { href: `${base}/settings`, label: "Settings", icon: Settings, show: has("organization", "update") },
      ]
    : [];
  const active = (href: string) => (href === base ? path === href : path === href || path.startsWith(href + "/"));
  return (
    <Sidebar collapsible="icon">
      <SidebarHeader>
        <SidebarMenu>
          <SidebarMenuItem>
            <DropdownMenu>
              <DropdownMenuTrigger
                render={
                  <SidebarMenuButton size="lg" className="data-popup-open:bg-sidebar-accent">
                    <span className="flex size-8 shrink-0 items-center justify-center">
                      <Logo withName={false} />
                    </span>
                    <span className="grid flex-1 text-left leading-tight">
                      <span className="truncate font-semibold">{current?.name ?? "Ore Hub"}</span>
                      <span className="truncate text-xs text-muted-foreground">
                        {current ? current.role.split(",").join(", ") : `${orgs.length} organization${orgs.length === 1 ? "" : "s"}`}
                      </span>
                    </span>
                    <ChevronsUpDown className="ml-auto size-4 text-muted-foreground" />
                  </SidebarMenuButton>
                }
              />
              <DropdownMenuContent className="min-w-60" align="start">
                <DropdownMenuGroup>
                  <DropdownMenuLabel>Organizations</DropdownMenuLabel>
                  {orgs.length === 0 && <div className="px-2 py-1.5 text-sm text-muted-foreground">You aren&apos;t in an organization yet.</div>}
                  {orgs.map((o) => (
                    <DropdownMenuItem key={o.slug} onClick={() => router.push(`/app/o/${o.slug}`)}>
                      <Boxes className="size-4" />
                      <span className="flex-1 truncate">{o.name}</span>
                      {o.slug === current?.slug && <Check className="size-4" />}
                    </DropdownMenuItem>
                  ))}
                </DropdownMenuGroup>
                {superadmin && (
                  <>
                    <DropdownMenuSeparator />
                    <DropdownMenuItem onClick={() => router.push("/app/admin?tab=orgs&new=1")}>New organization</DropdownMenuItem>
                  </>
                )}
              </DropdownMenuContent>
            </DropdownMenu>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarHeader>
      <SidebarContent>
        {current && (
          <>
            <NavGroup label="Work" items={work} active={active} />
            <NavGroup label="Organization" items={manage} active={active} />
          </>
        )}
        <NavGroup
          label="Hub"
          active={active}
          items={[
            { href: "/app/admin", label: "Users & organizations", icon: Shield, show: superadmin },
            { href: "/docs", label: "Documentation", icon: BookOpen, show: true },
          ]}
        />
      </SidebarContent>
      <SidebarFooter>
        <SidebarMenu>
          <SidebarMenuItem>
            <DropdownMenu>
              <DropdownMenuTrigger
                render={
                  <SidebarMenuButton size="lg">
                    <Avatar className="size-8 rounded-md">
                      <AvatarFallback className="rounded-md">{initials(user.name)}</AvatarFallback>
                    </Avatar>
                    <span className="grid flex-1 text-left leading-tight">
                      <span className="truncate font-medium">{user.name}</span>
                      <span className="truncate text-xs text-muted-foreground">{user.email}</span>
                    </span>
                    <ChevronsUpDown className="ml-auto size-4 text-muted-foreground" />
                  </SidebarMenuButton>
                }
              />
              <DropdownMenuContent side="top" align="start" className="min-w-56">
                <DropdownMenuItem onClick={() => router.push("/app/profile")}>
                  <UserRound className="size-4" /> Profile and security
                </DropdownMenuItem>
                <DropdownMenuItem onClick={() => setTheme(resolvedTheme === "dark" ? "light" : "dark")}>
                  {resolvedTheme === "dark" ? <Sun className="size-4" /> : <Moon className="size-4" />}
                  {resolvedTheme === "dark" ? "Light theme" : "Dark theme"}
                </DropdownMenuItem>
                <DropdownMenuSeparator />
                <DropdownMenuItem
                  onClick={async () => {
                    await api("POST", "/logout").catch(() => {});
                    location.assign("/login");
                  }}
                >
                  <LogOut className="size-4" /> Sign out
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarFooter>
      <SidebarRail />
    </Sidebar>
  );
}

function NavGroup({
  label, items, active,
}: {
  label: string;
  items: { href: string; label: string; icon: React.ComponentType<{ className?: string }>; show: boolean }[];
  active: (h: string) => boolean;
}) {
  const shown = items.filter((i) => i.show);
  if (!shown.length) return null;
  return (
    <SidebarGroup>
      <SidebarGroupLabel>{label}</SidebarGroupLabel>
      <SidebarMenu>
        {shown.map((i) => (
          <SidebarMenuItem key={i.href}>
            <SidebarMenuButton isActive={active(i.href)} tooltip={i.label} render={<Link href={i.href} />}>
              <i.icon />
              <span>{i.label}</span>
            </SidebarMenuButton>
          </SidebarMenuItem>
        ))}
      </SidebarMenu>
    </SidebarGroup>
  );
}
