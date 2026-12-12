/**
 * The few Next.js APIs the pages use, on wouter: Link, useRouter,
 * usePathname, useSearchParams. Keeps the ported components close to the old ones.
 */
import { forwardRef, type AnchorHTMLAttributes, type ReactNode } from "react";
import { Link as WLink } from "wouter";
import { navigate, useBrowserLocation, useSearch } from "wouter/use-browser-location";
import { refresh } from "./data";

type LinkProps = Omit<AnchorHTMLAttributes<HTMLAnchorElement>, "href"> & { href: string; children?: ReactNode; prefetch?: boolean };

export const Link = forwardRef<HTMLAnchorElement, LinkProps>(function Link({ href, prefetch: _p, ...rest }, ref) {
  // external links and in-page anchors are plain <a>
  if (/^(https?:|mailto:|#)/.test(href)) return <a ref={ref} href={href} {...rest} />;
  // "~" makes the path absolute inside nested routes
  return <WLink ref={ref} href={"~" + href} {...(rest as object)} />;
});

export function useRouter() {
  return {
    push: (to: string) => navigate(to),
    replace: (to: string) => navigate(to, { replace: true }),
    refresh,
    back: () => history.back(),
  };
}

export function usePathname() {
  return useBrowserLocation()[0];
}

export function useSearchParams() {
  return new URLSearchParams(useSearch());
}
