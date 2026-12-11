import "server-only"; // remove while running `pnpm auth:schema`
import { betterAuth } from "better-auth";
import { drizzleAdapter } from "better-auth/adapters/drizzle";
import { nextCookies } from "better-auth/next-js";
import { admin, organization } from "better-auth/plugins";
import { db } from "@/lib/db";
import * as schema from "@/lib/db/schema";
import { ac, roles, siteAc, siteRoles } from "@/lib/permissions";

export const auth = betterAuth({
  appName: "Ore Hub",
  database: drizzleAdapter(db, { provider: "pg", schema }),
  emailAndPassword: {
    enabled: true,
    // accounts are made by a super admin (or the first-run setup page)
    disableSignUp: true,
    minPasswordLength: 8,
  },
  session: { cookieCache: { enabled: true, maxAge: 60 } },
  plugins: [
    admin({ ac: siteAc, roles: siteRoles, adminRoles: ["superadmin"], defaultRole: "user" }),
    organization({
      ac,
      roles,
      allowUserToCreateOrganization: async (user) => (user as { role?: string }).role === "superadmin",
      dynamicAccessControl: { enabled: true },
      creatorRole: "owner",
    }),
    nextCookies(),
  ],
});

export type Session = typeof auth.$Infer.Session;
