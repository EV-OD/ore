import { createFromSource } from "fumadocs-core/search/server";
import { source } from "@/lib/source";

// A prebuilt index the browser searches itself: works on the static docs copy too.
export const revalidate = false;
export const { staticGET: GET } = createFromSource(source);
