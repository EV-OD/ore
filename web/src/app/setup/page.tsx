import { redirect } from "next/navigation";
import { connection } from "next/server";
import { Logo } from "@/components/logo";
import { needsSetup } from "@/server/actions/setup";
import { SetupForm } from "./setup-form";

export const metadata = { title: "Set up" };

export default async function SetupPage() {
  await connection(); // checked per request, never prerendered
  if (!(await needsSetup())) redirect("/login");
  return (
    <main className="mx-auto flex min-h-svh max-w-md flex-col justify-center p-8">
      <Logo />
      <h1 className="mt-10 text-2xl font-semibold">Create the super admin</h1>
      <p className="mt-2 text-sm text-muted-foreground">
        This account manages every user and organization on this Ore Hub. This page only works once, while there are no accounts.
      </p>
      <SetupForm />
    </main>
  );
}
