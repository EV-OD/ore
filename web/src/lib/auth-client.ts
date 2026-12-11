"use client";
import { createAuthClient } from "better-auth/react";
import { adminClient, organizationClient } from "better-auth/client/plugins";
import { ac, roles, siteAc, siteRoles } from "@/lib/permissions";

export const authClient = createAuthClient({
  plugins: [adminClient({ ac: siteAc, roles: siteRoles }), organizationClient({ ac, roles, dynamicAccessControl: { enabled: true } })],
});
