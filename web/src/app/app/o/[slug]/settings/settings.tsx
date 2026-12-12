"use client";
import { useState } from "react";
import { useRouter } from "next/navigation";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ConfirmButton, useAction } from "@/components/app/kit";
import { updateOrganization } from "@/server/actions/org";
import { deleteOrganization } from "@/server/actions/admin";

export function OrgSettings({ slug, name, id, superadmin }: { slug: string; name: string; id: string; superadmin: boolean }) {
  const { run, pending } = useAction();
  const router = useRouter();
  const [v, setV] = useState(name);
  return (
    <div className="max-w-xl space-y-12">
      <form
        className="space-y-3"
        onSubmit={(e) => {
          e.preventDefault();
          run(() => updateOrganization(slug, { name: v }), "Name saved");
        }}
      >
        <div className="space-y-1.5">
          <Label htmlFor="org-name">Organization name</Label>
          <Input id="org-name" value={v} onChange={(e) => setV(e.target.value)} required />
          <p className="text-xs text-muted-foreground">The address stays /app/o/{slug}.</p>
        </div>
        <Button type="submit" disabled={pending || v === name}>Save name</Button>
      </form>
      {superadmin && (
        <section className="rounded-lg border border-destructive/30 p-5">
          <h2 className="font-semibold">Delete this organization</h2>
          <p className="mt-1 text-sm text-muted-foreground">
            Removes its members, environments, connections, roles, saved searches and Ore files from Ore Hub. Log files on disk are left for you to remove.
          </p>
          <div className="mt-4">
            <ConfirmButton
              variant="destructive"
              size="default"
              title={`Delete ${name}?`}
              description="This can't be undone."
              confirm="Delete organization"
              onConfirm={() => run(() => deleteOrganization(id), "Organization deleted", () => router.replace("/app"))}
            >
              Delete organization
            </ConfirmButton>
          </div>
        </section>
      )}
    </div>
  );
}
