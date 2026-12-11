/**
 * Local demo data:  pnpm seed
 *   - super admin, plus an organization "Acme" with an admin and a member
 *   - environment "local" with connections to oredb's test clusters (oredb/testenv/pg.sh)
 *   - 200k generated log events in Acme's log store
 * Passwords are generated and written to .dev-accounts (gitignored).
 * Run with --conditions=react-server so `server-only` imports resolve (see package.json).
 */
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import { randomBytes } from "node:crypto";
import { execFileSync } from "node:child_process";

for (const line of readFileSync(".env.local", "utf8").split("\n")) {
  const m = line.match(/^([A-Z_]+)=(.*)$/);
  if (m && !process.env[m[1]]) process.env[m[1]] = m[2];
}

async function main() {
  const { auth } = await import("@/lib/auth");
  const { db, pool } = await import("@/lib/db");
  const { user, environment, connection, organization } = await import("@/lib/db/schema");
  const { seal } = await import("@/server/crypto");
  const { orgDir, OREDB_BIN } = await import("@/server/run");
  const { eq } = await import("drizzle-orm");

  const pw = () => randomBytes(9).toString("base64url");
  const accounts: [string, string, string][] = [];
  async function ensureUser(email: string, name: string, role: "superadmin" | "user") {
    const [u] = await db.select().from(user).where(eq(user.email, email));
    if (u) return u.id;
    const p = pw();
    const r = await auth.api.createUser({ body: { email, name, password: p, role } });
    await db.update(user).set({ emailVerified: true, role }).where(eq(user.id, r.user.id));
    accounts.push([role === "superadmin" ? "superadmin" : name.toLowerCase().split(" ")[0], email, p]);
    return r.user.id;
  }
  await ensureUser("admin@orehub.test", "Hub Admin", "superadmin");
  const ada = await ensureUser("ada@acme.test", "Ada Admin", "user");
  const max = await ensureUser("max@acme.test", "Max Member", "user");

  let [org] = await db.select().from(organization).where(eq(organization.slug, "acme"));
  if (!org) {
    const o = await auth.api.createOrganization({ body: { name: "Acme", slug: "acme", userId: ada } });
    [org] = await db.select().from(organization).where(eq(organization.id, o!.id));
    await auth.api.addMember({ body: { organizationId: org.id, userId: max, role: "member" } });
    const [env] = await db.insert(environment).values({ organizationId: org.id, name: "local", description: "oredb's test clusters on this machine", createdBy: ada }).returning();
    await db.insert(connection).values([
      { organizationId: org.id, environmentId: env.id, name: "pg16 primary", host: "127.0.0.1", port: 54321, database: "oredb", username: "oredb", passwordEnc: seal("oredb"), sslmode: "disable", readOnly: true, createdBy: ada },
      { organizationId: org.id, environmentId: env.id, name: "pg16 standby", host: "127.0.0.1", port: 54322, database: "oredb", username: "oredb", passwordEnc: seal("oredb"), sslmode: "disable", replication: true, readOnly: true, createdBy: ada },
    ]);
    const dir = await orgDir(org.id, "logs");
    execFileSync(OREDB_BIN, ["store", "gen", "--dir", dir, "--rows", "200000", "--hours", "6", "--streams", "40"], { stdio: "inherit" });
  }

  if (accounts.length) {
    const head = existsSync(".dev-accounts") ? "" : "# local test accounts (gitignored)\n";
    writeFileSync(".dev-accounts", head + accounts.map((a) => a.join("  ")).join("\n") + "\n", { flag: "a" });
    console.log(`created ${accounts.length} account(s); passwords are in .dev-accounts`);
  } else console.log("nothing to do: demo data already exists");
  await pool.end();
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
