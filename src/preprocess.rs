//! `import "file.ore";` — textual paste, like a macro.
//!
//! An import line is replaced by the full (recursively expanded) contents of
//! the imported file, *at the exact place the line appears*. It can be at the
//! top of a file, between functions, or even inside a function body — the
//! imported lines simply land there, the way `#include` works in C.
//!
//! Rules:
//!   * the import must be alone on its line: `import "path.ore";`
//!   * the path is searched relative to the importing file first, then in
//!     each include directory (`-I dir`, plus the compiler's own folder so
//!     `import "std/serial.ore";` always works)
//!   * a file that (directly or indirectly) imports itself is an error
//!   * importing the same file twice pastes it twice — exactly like a macro
//!   * `import once "file.ore";` skips the paste if that file was already
//!     pasted anywhere earlier (an include guard, for shared library files)
//!   * a file containing a `#once` line guards itself: every import of it
//!     after the first one is skipped, plain `import` or not
//!
//! We keep a line map so every error and every assembly comment points at the
//! original `file:line`, not at the pasted position.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Line {
    pub file: usize,
    pub line: usize, // 1-based line in `file`
    pub text: String,
}

#[derive(Debug, Default)]
pub struct Source {
    pub files: Vec<String>,
    pub lines: Vec<Line>,
}

impl Source {
    /// The expanded program as one string (what the lexer sees).
    pub fn text(&self) -> String {
        let mut s = String::new();
        for l in &self.lines {
            s.push_str(&l.text);
            s.push('\n');
        }
        s
    }

    /// `file:line` for an expanded-line index.
    pub fn loc(&self, idx: usize) -> String {
        match self.lines.get(idx) {
            Some(l) => format!("{}:{}", self.files[l.file], l.line),
            None => "<end of input>".to_string(),
        }
    }

    pub fn line_text(&self, idx: usize) -> &str {
        self.lines.get(idx).map(|l| l.text.trim()).unwrap_or("")
    }

    fn file_id(&mut self, name: String) -> usize {
        if let Some(i) = self.files.iter().position(|f| *f == name) {
            return i;
        }
        self.files.push(name);
        self.files.len() - 1
    }
}

/// If `line` is an import line, return (quoted path, once?).
fn import_path(line: &str) -> Option<Result<(String, bool), String>> {
    let t = line.trim();
    let rest = t.strip_prefix("import")?;
    if !rest.starts_with(|c: char| c.is_whitespace() || c == '"') {
        return None; // e.g. an identifier like `imported`
    }
    let mut rest = rest.trim_start();
    let once = rest.starts_with("once") && rest[4..].starts_with(|c: char| c.is_whitespace() || c == '"');
    if once {
        rest = rest[4..].trim_start();
    }
    let Some(rest) = rest.strip_prefix('"') else {
        return Some(Err("expected a quoted path: import \"file.ore\";".into()));
    };
    let Some(end) = rest.find('"') else {
        return Some(Err("unterminated import path".into()));
    };
    let path = rest[..end].to_string();
    let tail = rest[end + 1..].trim_start();
    let tail = tail.strip_prefix(';').unwrap_or(tail).trim();
    if !(tail.is_empty() || tail.starts_with("//")) {
        return Some(Err("an import must be alone on its line".into()));
    }
    Some(Ok((path, once)))
}

fn display(p: &Path) -> String {
    if let Ok(cwd) = std::env::current_dir() {
        if let Ok(rel) = p.strip_prefix(&cwd) {
            return rel.display().to_string();
        }
    }
    p.display().to_string()
}

fn resolve(path: &str, from_dir: &Path, includes: &[PathBuf]) -> Option<PathBuf> {
    std::iter::once(from_dir.to_path_buf())
        .chain(includes.iter().cloned())
        .map(|d| d.join(path))
        .find(|p| p.is_file())
}

pub fn expand(root: &Path, includes: &[PathBuf]) -> Result<Source, String> {
    let mut src = Source::default();
    let canon = root
        .canonicalize()
        .map_err(|e| format!("cannot open {}: {e}", root.display()))?;
    let mut stack = Vec::new();
    let mut pasted = std::collections::HashSet::new();
    pasted.insert(canon.clone());
    expand_file(&canon, root.display().to_string(), includes, &mut stack, &mut pasted, &mut src)?;
    Ok(src)
}

fn expand_file(
    path: &Path,
    shown: String,
    includes: &[PathBuf],
    stack: &mut Vec<PathBuf>,
    pasted: &mut std::collections::HashSet<PathBuf>,
    src: &mut Source,
) -> Result<(), String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("cannot read {shown}: {e}"))?;
    let fid = src.file_id(shown.clone());
    let is_root = stack.is_empty();
    stack.push(path.to_path_buf());
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();

    // .oml markup is translated to Ore first; the generated lines keep the
    // .oml line numbers, and their own imports are expanded like any other
    let lines: Vec<(String, usize)> = if path.extension().is_some_and(|e| e == "oml") {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
        crate::oml::translate(&text, &stem, is_root, &shown)?
    } else {
        text.lines().enumerate().map(|(i, l)| (l.to_string(), i + 1)).collect()
    };

    for (raw, lineno) in &lines {
        let (raw, lineno) = (raw.as_str(), *lineno);
        match import_path(raw) {
            None if raw.trim() == "#once" => {
                src.lines.push(Line { file: fid, line: lineno, text: "// #once: this file is pasted at most once".into() })
            }
            None => src.lines.push(Line { file: fid, line: lineno, text: raw.to_string() }),
            Some(Err(msg)) => return Err(format!("{shown}:{lineno}: {msg}")),
            Some(Ok((p, once))) => {
                let Some(found) = resolve(&p, &dir, includes) else {
                    return Err(format!(
                        "{shown}:{lineno}: cannot find import \"{p}\" (looked next to {shown} and in the include dirs)"
                    ));
                };
                let found = found.canonicalize().map_err(|e| e.to_string())?;
                if let Some(pos) = stack.iter().position(|s| *s == found) {
                    let chain: Vec<String> =
                        stack[pos..].iter().map(|s| display(s)).chain([display(&found)]).collect();
                    return Err(format!("{shown}:{lineno}: import cycle: {}", chain.join(" -> ")));
                }
                // Marker comments keep the paste visible in `orec expand` output.
                // They map back to the import line itself.
                let indent: String = raw.chars().take_while(|c| c.is_whitespace()).collect();
                // .oml components are always pasted once (they define new_X)
                let self_guarded = found.extension().is_some_and(|e| e == "oml")
                    || std::fs::read_to_string(&found)
                        .map(|t| t.lines().any(|l| l.trim() == "#once"))
                        .unwrap_or(false);
                if (once || self_guarded) && pasted.contains(&found) {
                    src.lines.push(Line {
                        file: fid,
                        line: lineno,
                        text: format!("{indent}// --- import once \"{p}\": already pasted, skipped"),
                    });
                    continue;
                }
                pasted.insert(found.clone());
                src.lines.push(Line {
                    file: fid,
                    line: lineno,
                    text: format!("{indent}// >>> import \"{p}\" (pasted from {})", display(&found)),
                });
                expand_file(&found, display(&found), includes, stack, pasted, src)?;
                src.lines.push(Line {
                    file: fid,
                    line: lineno,
                    text: format!("{indent}// <<< end import \"{p}\""),
                });
            }
        }
    }
    stack.pop();
    Ok(())
}
