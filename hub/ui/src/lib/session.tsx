import { createContext, useContext } from "react";
import type { Perms } from "./types";

export type Me = {
  user: { id: string; name: string; email: string; role: string; superadmin: boolean };
  orgs: { id: string; name: string; slug: string; role: string }[];
};

export const MeContext = createContext<Me | null>(null);
export const useMe = () => useContext(MeContext)!;

export type OrgCtx = {
  org: { id: string; name: string; slug: string; createdAt: number };
  role: string;
  perms: Perms;
  superadmin: boolean;
  can: (resource: keyof Perms | string, action: string) => boolean;
};

export const OrgContext = createContext<OrgCtx | null>(null);
/** the organization of the current /app/o/:slug page */
export const useOrg = () => useContext(OrgContext)!;
