import { render } from "preact";
import { Suspense, lazy, type ComponentType } from "react";
import { Route, Switch, Redirect } from "wouter";
import { Toaster } from "sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import { AppLayout, OrgLayout } from "@/components/app/shell";
import { Loading } from "@/components/app/kit";
import "./styles.css";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const page = (f: () => Promise<{ default: ComponentType<any> }>) => lazy(f);

const Landing = page(() => import("./pages/landing"));
const Login = page(() => import("./pages/login"));
const Setup = page(() => import("./pages/setup"));
const Docs = page(() => import("./pages/docs"));
const AppHome = page(() => import("./pages/app-home"));
const Profile = page(() => import("./pages/profile"));
const Admin = page(() => import("./pages/admin"));
const Overview = page(() => import("./pages/org/overview"));
const Consolep = page(() => import("./pages/org/console"));
const Logs = page(() => import("./pages/org/logs"));
const LogSettings = page(() => import("./pages/org/log-settings"));
const Ide = page(() => import("./pages/org/ide"));
const Environments = page(() => import("./pages/org/environments"));
const Agents = page(() => import("./pages/org/agents"));
const Members = page(() => import("./pages/org/members"));
const Roles = page(() => import("./pages/org/roles"));
const Activity = page(() => import("./pages/org/activity"));
const Settings = page(() => import("./pages/org/settings"));

function NotFound() {
  return (
    <div className="flex min-h-svh flex-col items-center justify-center gap-2 p-6 text-center">
      <h1 className="text-xl font-semibold">Page not found</h1>
      <a className="text-sm text-primary underline underline-offset-4" href="/app">Go to Ore Hub</a>
    </div>
  );
}

function App() {
  return (
    <TooltipProvider>
      <Suspense fallback={<Loading />}>
        <Switch>
          <Route path="/" component={Landing} />
          <Route path="/login" component={Login} />
          <Route path="/setup" component={Setup} />
          <Route path="/docs/*?" component={Docs} />
          <Route path="/app/o/:slug" nest>
            <OrgLayout>
              <Suspense fallback={<Loading />}>
                <Switch>
                  <Route path="/" component={Overview} />
                  <Route path="/console" component={Consolep} />
                  <Route path="/logs" component={Logs} />
                  <Route path="/logs/settings" component={LogSettings} />
                  <Route path="/ide" component={Ide} />
                  <Route path="/environments" component={Environments} />
                  <Route path="/agents" component={Agents} />
                  <Route path="/members" component={Members} />
                  <Route path="/roles" component={Roles} />
                  <Route path="/activity" component={Activity} />
                  <Route path="/settings" component={Settings} />
                  <Route component={NotFound} />
                </Switch>
              </Suspense>
            </OrgLayout>
          </Route>
          <Route path="/app" nest>
            <AppLayout>
              <Suspense fallback={<Loading />}>
                <Switch>
                  <Route path="/" component={AppHome} />
                  <Route path="/profile" component={Profile} />
                  <Route path="/admin" component={Admin} />
                  <Route component={NotFound} />
                </Switch>
              </Suspense>
            </AppLayout>
          </Route>
          <Route path="/app/*">{() => <Redirect to="/app" />}</Route>
          <Route component={NotFound} />
        </Switch>
      </Suspense>
      <Toaster richColors closeButton />
    </TooltipProvider>
  );
}

render(<App />, document.getElementById("app")!);
