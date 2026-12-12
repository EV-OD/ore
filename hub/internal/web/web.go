// Package web holds the built SPA (hub/ui, `pnpm build` writes dist/ here).
package web

import (
	"embed"
	"io/fs"
)

//go:embed all:dist
var dist embed.FS

// FS is the SPA's files with dist/ as the root.
func FS() fs.FS {
	f, _ := fs.Sub(dist, "dist")
	return f
}
