import { useEffect, useState } from "react";

/** light/dark: saved in localStorage, else the system's; index.html applies it before paint */
export function useTheme() {
  const [dark, setDark] = useState(() => document.documentElement.classList.contains("dark"));
  useEffect(() => {
    document.documentElement.classList.toggle("dark", dark);
  }, [dark]);
  return {
    resolvedTheme: dark ? "dark" : "light",
    setTheme: (t: "light" | "dark") => {
      localStorage.setItem("theme", t);
      setDark(t === "dark");
    },
  };
}
