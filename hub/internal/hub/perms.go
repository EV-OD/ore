package hub

import (
	"context"
	"encoding/json"
	"strings"
)

// Everything a member of an organization can be allowed to do. Same names as
// the old Hub, so imported custom roles keep working.
var statement = map[string][]string{
	"organization": {"update", "delete"},
	"member":       {"create", "update", "delete"},
	"invitation":   {"create", "cancel"},
	"team":         {"create", "update", "delete"},
	"ac":           {"create", "read", "update", "delete"},
	"environment":  {"create", "update", "delete"},
	"connection":   {"create", "update", "delete", "use"},
	"agent":        {"create", "delete"},
	"query":        {"run", "write"},
	"oredb":        {"wal", "mirror"},
	"logs":         {"read", "ingest", "manage"},
	"ore":          {"run"},
}

// the order of groups in the role editor
var permissionOrder = []string{"environment", "connection", "agent", "query", "oredb", "logs", "ore", "member", "invitation", "organization", "ac"}

type Perms map[string][]string

func (p Perms) Can(resource, action string) bool {
	for _, a := range p[resource] {
		if a == action {
			return true
		}
	}
	return false
}

func (p Perms) add(q Perms) {
	for k, acts := range q {
		for _, a := range acts {
			if !p.Can(k, a) {
				p[k] = append(p[k], a)
			}
		}
	}
}

func everything() Perms {
	p := Perms{}
	for k, v := range statement {
		p[k] = append([]string(nil), v...)
	}
	return p
}

func without(p Perms, resource string, drop ...string) Perms {
	keep := []string{}
	for _, a := range p[resource] {
		if !contains(drop, a) {
			keep = append(keep, a)
		}
	}
	p[resource] = keep
	return p
}

var builtinRoles = map[string]func() Perms{
	"owner": everything,
	// like better-auth's admin: everything but deleting the organization
	"admin": func() Perms { return without(everything(), "organization", "delete") },
	"member": func() Perms {
		return Perms{"connection": {"use"}, "query": {"run"}, "logs": {"read"}, "ore": {"run"}, "ac": {"read"}}
	},
	"viewer": func() Perms { return Perms{"logs": {"read"}} },
}

var builtinOrder = []string{"owner", "admin", "member", "viewer"}

func contains(xs []string, x string) bool {
	for _, y := range xs {
		if y == x {
			return true
		}
	}
	return false
}

func splitRoles(s string) []string {
	out := []string{}
	for _, r := range strings.Split(s, ",") {
		if r = strings.TrimSpace(r); r != "" {
			out = append(out, r)
		}
	}
	return out
}

// memberPerms is the union of the permissions of every role a member has.
func (s *Server) memberPerms(ctx context.Context, orgID, roles string) Perms {
	p := Perms{}
	for _, r := range splitRoles(roles) {
		if f, ok := builtinRoles[r]; ok {
			p.add(f())
			continue
		}
		var js string
		if err := s.db.QueryRowContext(ctx, "SELECT permission FROM org_role WHERE organization_id=? AND role=?", orgID, r).Scan(&js); err == nil {
			var q Perms
			if json.Unmarshal([]byte(js), &q) == nil {
				p.add(q)
			}
		}
	}
	return p
}

// cleanPermission keeps only known resources and actions.
func cleanPermission(in Perms) (Perms, error) {
	out := Perms{}
	for k, acts := range in {
		allowed, ok := statement[k]
		if !ok {
			return nil, userErr("Unknown permission group %s.", k)
		}
		for _, a := range acts {
			if contains(allowed, a) && !contains(out[k], a) {
				out[k] = append(out[k], a)
			}
		}
		if len(out[k]) == 0 {
			delete(out, k)
		}
	}
	return out, nil
}
