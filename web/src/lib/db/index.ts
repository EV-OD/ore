import "server-only";
import { drizzle } from "drizzle-orm/node-postgres";
import { Pool } from "pg";
import * as schema from "./schema";

const g = globalThis as unknown as { hubPool?: Pool };
export const pool = (g.hubPool ??= new Pool({ connectionString: process.env.DATABASE_URL, max: 10 }));
export const db = drizzle(pool, { schema });
