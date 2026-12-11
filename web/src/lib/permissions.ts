import { createAccessControl } from "better-auth/plugins/access";
import { defaultStatements, adminAc, ownerAc, memberAc } from "better-auth/plugins/organization/access";

/** Everything a member of an organization can be allowed to do. */
export const statement = {
  ...defaultStatements,
  environment: ["create", "update", "delete"],
  connection: ["create", "update", "delete", "use"],
  query: ["run", "write"],
  oredb: ["wal", "mirror"],
  logs: ["read", "ingest", "manage"],
  ore: ["run"],
} as const;

export type Resource = keyof typeof statement;

export const ac = createAccessControl(statement);

const all = {
  environment: ["create", "update", "delete"],
  connection: ["create", "update", "delete", "use"],
  query: ["run", "write"],
  oredb: ["wal", "mirror"],
  logs: ["read", "ingest", "manage"],
  ore: ["run"],
} as const;

export const roles = {
  owner: ac.newRole({ ...ownerAc.statements, ...all }),
  admin: ac.newRole({ ...adminAc.statements, ...all }),
  member: ac.newRole({
    ...memberAc.statements,
    connection: ["use"],
    query: ["run"],
    logs: ["read"],
    ore: ["run"],
  }),
  viewer: ac.newRole({ logs: ["read"] }),
};

/** Labels for the permission editor. */
export const permissionHelp: Record<string, { title: string; actions: Record<string, string> }> = {
  environment: { title: "Environments", actions: { create: "Create", update: "Rename", delete: "Delete" } },
  connection: {
    title: "Database connections",
    actions: { create: "Add", update: "Edit", delete: "Delete", use: "Use in the console (without seeing the password)" },
  },
  query: { title: "SQL", actions: { run: "Run read-only queries", write: "Run statements that change data" } },
  oredb: { title: "oredb", actions: { wal: "Read the WAL stream", mirror: "Mirror tables" } },
  logs: { title: "Logs", actions: { read: "Search", ingest: "Manage ingest keys", manage: "Retention and compaction" } },
  ore: { title: "Ore", actions: { run: "Build and run Ore programs" } },
  member: { title: "Members", actions: { create: "Add", update: "Change roles", delete: "Remove" } },
  invitation: { title: "Invitations", actions: { create: "Invite", cancel: "Cancel" } },
  organization: { title: "Organization", actions: { update: "Edit settings", delete: "Delete" } },
  ac: { title: "Roles", actions: { create: "Create", read: "View", update: "Edit", delete: "Delete" } },
};

// ---- site-wide roles (admin plugin): the super admin manages users and organizations
import { defaultStatements as siteStatements, adminAc as siteAdminAc, userAc as siteUserAc } from "better-auth/plugins/admin/access";

export const siteAc = createAccessControl(siteStatements);
export const siteRoles = { superadmin: siteAc.newRole(siteAdminAc.statements), user: siteAc.newRole(siteUserAc.statements) };
