/**
 * Create the first super admin from the command line (production setup).
 *   pnpm exec tsx --conditions=react-server scripts/create-admin.ts admin@example.com ["Name"]
 * Does nothing if any user exists. Prints the email and a generated password.
 */
import { randomBytes } from "node:crypto";

async function main() {
  const [email, name = "Super admin"] = process.argv.slice(2);
  if (!email) throw new Error("usage: create-admin.ts EMAIL [NAME]");
  const { auth } = await import("@/lib/auth");
  const { db, pool } = await import("@/lib/db");
  const { user } = await import("@/lib/db/schema");
  const { count } = await import("drizzle-orm");
  const [{ n }] = await db.select({ n: count() }).from(user);
  if (n > 0) {
    console.error("There are users already; nothing to do.");
    await pool.end();
    return;
  }
  const password = randomBytes(12).toString("base64url");
  await auth.api.createUser({ body: { email, name, password, role: "superadmin" } });
  console.log(`email: ${email}\npassword: ${password}\n(change it after signing in: Profile -> Password)`);
  await pool.end();
}
main().catch((e) => {
  console.error(e);
  process.exit(1);
});
