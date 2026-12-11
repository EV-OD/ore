import "server-only";
import { db } from "@/lib/db";
import { activity } from "@/lib/db/schema";

export function record(a: typeof activity.$inferInsert) {
  return db.insert(activity).values({ ...a, text: a.text.slice(0, 4000), error: a.error?.slice(0, 2000) }).catch(() => {});
}
