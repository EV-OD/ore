//! OML — Ore Markup Language: QML-style UI files, translated into Ore.
//!
//! ```qml
//! import "logic.ore"            // Ore code the markup can call
//! import "TaskItem.oml"         // a component (file name = type name)
//!
//! Window {
//!     title: "Tasks"; width: 460; height: 380
//!     Column {
//!         padding: 20; spacing: 12
//!         Text { text: "My tasks"; font: "heading" }
//!         TextField { id: input; placeholder: "new task"; onAccepted: add_task() }
//!         Button { text: "Add"; onClicked: add_task() }
//!         ProgressBar { value: percent_done() }      // a binding
//!     }
//! }
//! ```
//!
//! There is no markup interpreter at run time. The preprocessor translates
//! an imported .oml file into Ore source — exactly what gets pasted in
//! place of the import — and the normal compiler takes it from there:
//!
//!   * every element becomes a `dom_new(DOM_TEXT, parent)` call (std/dom.ore)
//!   * every handler (`onClicked: ...`) becomes an Ore function the DOM calls
//!   * every non-literal value of a bindable property becomes a small
//!     function that std/dom.ore re-evaluates after each event
//!   * a component file `X.oml` becomes `fn new_X(parent) -> node`, plus
//!     `X_set_name(node, v)` / `X_name(node)` for each `property alias`
//!
//! Every generated line remembers the .oml line it came from, so compile
//! errors point into the markup.

pub type Lines = Vec<(String, usize)>;

#[derive(Debug)]
enum Value {
    /// `name: expression`
    Expr(String),
    /// `name: { statements }`
    Block(String),
}

#[derive(Debug)]
struct Prop {
    name: String,
    value: Value,
    line: usize,
}

#[derive(Debug)]
struct Alias {
    name: String,
    id: String,
    prop: String,
    line: usize,
}

#[derive(Debug)]
struct Elem {
    ty: String,
    line: usize,
    props: Vec<Prop>,
    aliases: Vec<Alias>,
    children: Vec<Elem>,
}

// ------------------------------------------------------------------ parser

struct P<'a> {
    s: &'a [u8],
    i: usize,
    line: usize,
    file: &'a str,
}

impl<'a> P<'a> {
    fn err<T>(&self, msg: impl AsRef<str>) -> Result<T, String> {
        Err(format!("{}:{}: {}", self.file, self.line, msg.as_ref()))
    }
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn starts(&self, t: &str) -> bool {
        self.s[self.i..].starts_with(t.as_bytes())
    }
    fn bump(&mut self) {
        if self.peek() == Some(b'\n') {
            self.line += 1;
        }
        self.i += 1;
    }
    /// whitespace, newlines and comments
    fn ws(&mut self) {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.bump(),
                Some(b'/') if self.starts("//") => {
                    while !matches!(self.peek(), None | Some(b'\n')) {
                        self.bump();
                    }
                }
                Some(b'/') if self.starts("/*") => {
                    while self.peek().is_some() && !self.starts("*/") {
                        self.bump();
                    }
                    self.i += 2;
                }
                _ => return,
            }
        }
    }
    /// spaces and tabs only
    fn inline_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.bump();
        }
    }
    fn ident(&mut self) -> Option<String> {
        let start = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == b'_') {
            self.bump();
        }
        if self.i == start || self.s[start].is_ascii_digit() {
            self.i = start;
            return None;
        }
        Some(String::from_utf8_lossy(&self.s[start..self.i]).into_owned())
    }
    fn expect_ident(&mut self, what: &str) -> Result<String, String> {
        match self.ident() {
            Some(s) => Ok(s),
            None => self.err(format!("expected {what}")),
        }
    }
    /// skip a "..." or '...' literal (the opening quote is at self.i)
    fn skip_quoted(&mut self) -> Result<(), String> {
        let q = self.peek().unwrap();
        self.bump();
        loop {
            match self.peek() {
                None | Some(b'\n') => return self.err("unterminated string"),
                Some(b'\\') => {
                    self.bump();
                    self.bump();
                }
                Some(c) if c == q => {
                    self.bump();
                    return Ok(());
                }
                _ => self.bump(),
            }
        }
    }
    /// `{ ... }` — the text inside balanced braces (strings and comments respected)
    fn block(&mut self) -> Result<String, String> {
        let start_line = self.line;
        self.bump(); // {
        let start = self.i;
        let mut depth = 1;
        loop {
            match self.peek() {
                None => {
                    self.line = start_line;
                    return self.err("unclosed `{`");
                }
                Some(b'"' | b'\'') => self.skip_quoted()?,
                Some(b'/') if self.starts("//") => {
                    while !matches!(self.peek(), None | Some(b'\n')) {
                        self.bump();
                    }
                }
                Some(b'{') => {
                    depth += 1;
                    self.bump();
                }
                Some(b'}') => {
                    depth -= 1;
                    if depth == 0 {
                        let text = String::from_utf8_lossy(&self.s[start..self.i]).into_owned();
                        self.bump();
                        return Ok(text);
                    }
                    self.bump();
                }
                _ => self.bump(),
            }
        }
    }
    /// an expression: up to `;`, a newline or a `}` at bracket depth 0
    fn expr(&mut self) -> Result<String, String> {
        let start = self.i;
        let mut depth = 0i32;
        loop {
            match self.peek() {
                None => break,
                Some(b'"' | b'\'') => self.skip_quoted()?,
                Some(b'(' | b'[') => {
                    depth += 1;
                    self.bump();
                }
                Some(b')' | b']') => {
                    depth -= 1;
                    self.bump();
                }
                Some(b';' | b'\n' | b'}') if depth <= 0 => break,
                Some(b'/') if self.starts("//") => break,
                _ => self.bump(),
            }
        }
        let text = String::from_utf8_lossy(&self.s[start..self.i]).trim().to_string();
        if text.is_empty() {
            return self.err("expected a value after `:`");
        }
        Ok(text)
    }

    fn element(&mut self, ty: String, line: usize) -> Result<Elem, String> {
        self.ws();
        if self.peek() != Some(b'{') {
            return self.err(format!("expected `{{` after `{ty}`"));
        }
        self.bump();
        let mut e = Elem { ty, line, props: Vec::new(), aliases: Vec::new(), children: Vec::new() };
        loop {
            self.ws();
            match self.peek() {
                None => return self.err(format!("`{}` (line {line}) is never closed with `}}`", e.ty)),
                Some(b'}') => {
                    self.bump();
                    return Ok(e);
                }
                Some(b';') => {
                    self.bump();
                    continue;
                }
                _ => {}
            }
            let l = self.line;
            let name = self.expect_ident("a property or an element")?;
            if name == "property" {
                // property alias title: label.text
                self.inline_ws();
                let kind = self.expect_ident("`alias`")?;
                if kind != "alias" {
                    return self.err("only `property alias name: someId.prop` is supported (keep state in Ore statics)");
                }
                self.inline_ws();
                let aname = self.expect_ident("the alias name")?;
                self.inline_ws();
                if self.peek() != Some(b':') {
                    return self.err("expected `:` in `property alias name: someId.prop`");
                }
                self.bump();
                self.inline_ws();
                let id = self.expect_ident("an element id")?;
                if self.peek() != Some(b'.') {
                    return self.err("expected `.prop` (e.g. label.text)");
                }
                self.bump();
                let prop = self.expect_ident("a property name")?;
                e.aliases.push(Alias { name: aname, id, prop, line: l });
                continue;
            }
            self.inline_ws();
            match self.peek() {
                Some(b':') => {
                    self.bump();
                    self.inline_ws();
                    let value = if self.peek() == Some(b'{') { Value::Block(self.block()?) } else { Value::Expr(self.expr()?) };
                    e.props.push(Prop { name, value, line: l });
                }
                Some(b'{') | Some(b'\n' | b'\r') => {
                    let child = self.element(name, l)?;
                    e.children.push(child);
                }
                _ => return self.err(format!("expected `:` (a property) or `{{` (an element) after `{name}`")),
            }
        }
    }
}

// ------------------------------------------------------------- generator

const BUILTINS: &[(&str, &str)] = &[
    ("Window", "DOM_WINDOW"),
    ("Item", "DOM_ITEM"),
    ("Rectangle", "DOM_RECT"),
    ("Column", "DOM_COLUMN"),
    ("Row", "DOM_ROW"),
    ("Text", "DOM_TEXT"),
    ("Button", "DOM_BUTTON"),
    ("CheckBox", "DOM_CHECKBOX"),
    ("TextField", "DOM_FIELD"),
    ("ProgressBar", "DOM_PROGRESS"),
];

fn allowed(ty: &str) -> &'static [&'static str] {
    match ty {
        "Window" => &["title", "width", "height", "padding", "interval", "onTimer", "onKey"],
        "Item" => &["padding"],
        "Rectangle" => &["padding", "color", "radius"],
        "Column" | "Row" => &["padding", "spacing"],
        "Text" => &["text", "number", "color", "font"],
        "Button" => &["text", "enabled", "color", "font", "onClicked"],
        "CheckBox" => &["text", "checked", "enabled", "onClicked", "onToggled"],
        "TextField" => &["text", "placeholder", "enabled", "font", "onAccepted"],
        "ProgressBar" => &["value"],
        _ => &[],
    }
}

const COMMON: &[&str] = &["id", "x", "y", "width", "height", "visible", "onCreated"];

/// a literal never needs re-evaluating
fn is_literal(v: &str) -> bool {
    let v = v.trim();
    let quoted = |q: char| v.len() >= 2 && v.starts_with(q) && v.ends_with(q) && !v[1..v.len() - 1].contains(q);
    let num = v.strip_prefix('-').unwrap_or(v);
    quoted('"')
        || quoted('\'')
        || v == "true"
        || v == "false"
        || (!num.is_empty() && num.chars().next().unwrap().is_ascii_digit() && num.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

fn ore_value(v: &str) -> String {
    match v.trim() {
        "true" => "1".into(),
        "false" => "0".into(),
        other => other.to_string(),
    }
}

fn unquote(v: &str) -> Option<&str> {
    let v = v.trim();
    (v.len() >= 2 && v.starts_with('"') && v.ends_with('"')).then(|| &v[1..v.len() - 1])
}

fn color_selector(name: &str) -> Option<String> {
    let sel = match name {
        "red" => "systemRedColor",
        "green" => "systemGreenColor",
        "blue" => "systemBlueColor",
        "orange" => "systemOrangeColor",
        "yellow" => "systemYellowColor",
        "purple" => "systemPurpleColor",
        "pink" => "systemPinkColor",
        "teal" => "systemTealColor",
        "indigo" => "systemIndigoColor",
        "brown" => "systemBrownColor",
        "mint" => "systemMintColor",
        "cyan" => "systemCyanColor",
        "gray" | "grey" => "systemGrayColor",
        "label" => "labelColor",
        "secondary" => "secondaryLabelColor",
        "background" => "windowBackgroundColor",
        "panel" => "controlBackgroundColor",
        "white" => "whiteColor",
        "black" => "blackColor",
        "clear" => "clearColor",
        other if other.ends_with("Color") && other.chars().all(|c| c.is_ascii_alphanumeric()) => other,
        _ => return None,
    };
    Some(sel.to_string())
}

fn font_code(name: &str) -> Option<u32> {
    Some(match name {
        "body" => 0,
        "bold" => 1,
        "heading" => 2,
        "small" => 3,
        "large" => 4,
        _ => return None,
    })
}

struct Gen<'a> {
    file: &'a str,
    stem: &'a str,
    components: Vec<String>,
    body: Lines,
    funcs: Lines,
    k: usize,
}

impl<'a> Gen<'a> {
    fn err<T>(&self, line: usize, msg: impl AsRef<str>) -> Result<T, String> {
        Err(format!("{}:{}: {}", self.file, line, msg.as_ref()))
    }
    fn emit(&mut self, s: impl Into<String>, line: usize) {
        self.body.push((format!("    {}", s.into()), line));
    }
    fn fresh(&mut self) -> usize {
        self.k += 1;
        self.k
    }

    /// `name: { code }` / `name: code` -> an Ore fn(this, key); returns its name
    fn handler(&mut self, p: &Prop) -> String {
        let n = self.fresh();
        let name = format!("__oml_{}_h{n}", self.stem);
        self.funcs.push((format!("fn {name}(this_: u64, key_: u64) {{          // {}", p.name), p.line));
        self.funcs.push(("    let this: u64 = this_;".into(), p.line));
        self.funcs.push(("    let key: u64 = key_;".into(), p.line));
        match &p.value {
            Value::Expr(e) => self.funcs.push((format!("    {e};"), p.line)),
            Value::Block(b) => {
                for (i, l) in b.lines().enumerate() {
                    self.funcs.push((format!("    {l}"), p.line + i));
                }
            }
        }
        self.funcs.push(("}".into(), p.line));
        name
    }

    /// a bindable property: literal -> set once, expression -> a binding
    fn bindable(&mut self, v: &str, setter: &str, p: &Prop) -> Result<(), String> {
        let Value::Expr(e) = &p.value else {
            return self.err(p.line, format!("`{}` takes a value, not a {{ block }}", p.name));
        };
        if is_literal(e) {
            self.emit(format!("{setter}({v}, {});", ore_value(e)), p.line);
        } else {
            let n = self.fresh();
            let name = format!("__oml_{}_b{n}", self.stem);
            self.funcs.push((format!("fn {name}(this_: u64) {{          // binding: {} = {e}", p.name), p.line));
            self.funcs.push(("    let this: u64 = this_;".into(), p.line));
            self.funcs.push((format!("    {setter}(this, {e});"), p.line));
            self.funcs.push(("}".into(), p.line));
            self.emit(format!("dom_bind({v}, {name});"), p.line);
        }
        Ok(())
    }

    fn expr_of<'p>(&self, p: &'p Prop) -> Result<&'p str, String> {
        match &p.value {
            Value::Expr(e) => Ok(e),
            Value::Block(_) => self.err(p.line, format!("`{}` takes a value, not a {{ block }}", p.name)),
        }
    }

    fn elem(&mut self, e: &Elem, parent: &str) -> Result<String, String> {
        let v = format!("n{}", self.fresh());
        let builtin = BUILTINS.iter().find(|(n, _)| *n == e.ty).map(|(_, k)| *k);
        let component = self.components.contains(&e.ty);
        if builtin.is_none() && !component {
            let names: Vec<&str> = BUILTINS.iter().map(|(n, _)| *n).collect();
            return self.err(
                e.line,
                format!(
                    "unknown element `{}` (built-ins: {}; a component needs `import \"{}.oml\"`)",
                    e.ty,
                    names.join(", "),
                    e.ty
                ),
            );
        }
        let find = |name: &str| e.props.iter().find(|p| p.name == name);

        // create the node
        if e.ty == "Window" {
            let w = find("width").map(|p| self.expr_of(p)).transpose()?.unwrap_or("400").to_string();
            let h = find("height").map(|p| self.expr_of(p)).transpose()?.unwrap_or("300").to_string();
            let t = find("title").map(|p| self.expr_of(p)).transpose()?.unwrap_or("\"Ore\"").to_string();
            self.emit(format!("let {v}: u64 = dom_window({w}, {h}, {t});"), e.line);
        } else if let Some(kind) = builtin {
            self.emit(format!("let {v}: u64 = dom_new({kind}, {parent});"), e.line);
        } else {
            self.emit(format!("let {v}: u64 = new_{}({parent});          // component", e.ty), e.line);
        }

        // properties
        let mut created = Vec::new();
        for p in &e.props {
            let ok = COMMON.contains(&p.name.as_str()) || allowed(&e.ty).contains(&p.name.as_str()) || component;
            if !ok {
                let mut names: Vec<&str> = COMMON.to_vec();
                names.extend(allowed(&e.ty));
                return self.err(p.line, format!("`{}` has no property `{}` (it has: {})", e.ty, p.name, names.join(", ")));
            }
            let n = p.name.as_str();
            match n {
                "width" | "height" | "title" if e.ty == "Window" => {}
                "id" => {
                    let id = self.expr_of(p)?;
                    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                        return self.err(p.line, "an id is a plain name: id: input");
                    }
                    self.emit(format!("dom_set_id({v}, \"{id}\");"), p.line);
                }
                "x" | "y" | "width" | "height" | "spacing" | "padding" => {
                    let ex = self.expr_of(p)?;
                    self.emit(format!("dom_set_{n}({v}, {ex});"), p.line);
                }
                "interval" => {
                    let ex = self.expr_of(p)?;
                    self.emit(format!("dom_interval = {ex};"), p.line);
                }
                "radius" => {
                    let ex = self.expr_of(p)?;
                    self.emit(format!("dom_set_radius({v}, {ex});"), p.line);
                }
                "placeholder" => {
                    let ex = self.expr_of(p)?;
                    self.emit(format!("dom_set_placeholder({v}, {ex});"), p.line);
                }
                "color" => {
                    let ex = self.expr_of(p)?;
                    let Some(sel) = unquote(ex).and_then(color_selector) else {
                        return self.err(p.line, "color: \"red\" (red green blue orange yellow purple pink teal indigo brown mint cyan gray label secondary background panel white black clear, or an NSColor selector like \"systemRedColor\")");
                    };
                    self.emit(format!("dom_set_color({v}, \"{sel}\");"), p.line);
                }
                "font" => {
                    let ex = self.expr_of(p)?;
                    let Some(code) = unquote(ex).and_then(font_code) else {
                        return self.err(p.line, "font: \"body\", \"bold\", \"heading\", \"small\" or \"large\"");
                    };
                    self.emit(format!("dom_set_font({v}, {code});"), p.line);
                }
                "onClicked" | "onToggled" => {
                    let h = self.handler(p);
                    self.emit(format!("dom_on_click({v}, {h});"), p.line);
                }
                "onAccepted" => {
                    let h = self.handler(p);
                    self.emit(format!("dom_on_accept({v}, {h});"), p.line);
                }
                "onTimer" => {
                    let h = self.handler(p);
                    self.emit(format!("dom_on_timer_fn = {h};"), p.line);
                }
                "onKey" => {
                    let h = self.handler(p);
                    self.emit(format!("dom_on_key_fn = {h};"), p.line);
                }
                "onCreated" => {
                    let h = self.handler(p);
                    created.push((h, p.line));
                }
                "text" | "number" | "value" | "checked" | "visible" | "enabled" if !component || COMMON.contains(&n) => {
                    self.bindable(&v, &format!("dom_set_{n}"), p)?;
                }
                // a component's own property: one of its `property alias`es
                _ if component => {
                    let setter = format!("{}_set_{n}", e.ty);
                    self.bindable(&v, &setter, p)?;
                }
                _ => unreachable!(),
            }
        }
        for c in &e.children {
            self.elem(c, &v)?;
        }
        for (h, line) in created {
            self.emit(format!("{h}({v}, 0);"), line);
        }
        Ok(v)
    }

    /// accessors for `property alias name: id.prop` on the component's root
    fn aliases(&mut self, root: &Elem) -> Result<(), String> {
        for a in &root.aliases {
            let target = find_id(root, &a.id)
                .map_or_else(|| self.err(a.line, format!("no element with `id: {}` in this component", a.id)), Ok)?;
            let ok = allowed(&target.ty).contains(&a.prop.as_str()) || ["visible", "x", "y", "width", "height"].contains(&a.prop.as_str());
            let settable = ["text", "number", "value", "checked", "visible", "enabled", "color", "placeholder"];
            if !ok || !settable.contains(&a.prop.as_str()) {
                return self.err(a.line, format!("can't alias `{}.{}` (a {} can expose: text, number, value, checked, visible, enabled, color, placeholder)", a.id, a.prop, target.ty));
            }
            let (stem, name, id, prop) = (self.stem, &a.name, &a.id, &a.prop);
            let line = a.line;
            self.funcs.push((format!("fn {stem}_set_{name}(node_: u64, v_: u64) {{     // property alias {name}: {id}.{prop}"), line));
            self.funcs.push(("    let v: u64 = v_;".into(), line));
            self.funcs.push((format!("    dom_set_{prop}(dom_find_in(node_, \"{id}\"), v);"), line));
            self.funcs.push(("}".into(), line));
            if ["text", "value", "checked", "visible"].contains(&prop.as_str()) {
                let ret = if prop == "text" { "*u8" } else { "u64" };
                self.funcs.push((format!("fn {stem}_{name}(node: u64) -> {ret} {{"), line));
                self.funcs.push((format!("    return dom_{prop}(dom_find_in(node, \"{id}\"));"), line));
                self.funcs.push(("}".into(), line));
            }
        }
        Ok(())
    }
}

fn find_id<'e>(e: &'e Elem, id: &str) -> Option<&'e Elem> {
    if e.props.iter().any(|p| p.name == "id" && matches!(&p.value, Value::Expr(v) if v.trim() == id)) {
        return Some(e);
    }
    e.children.iter().find_map(|c| find_id(c, id))
}

/// Translate one .oml file into Ore source lines (each tagged with its .oml line).
/// `stem` names the component; `is_root` adds a `main` that runs the UI.
pub fn translate(text: &str, stem: &str, is_root: bool, file: &str) -> Result<Lines, String> {
    if stem.is_empty() || !stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || stem.as_bytes()[0].is_ascii_digit() {
        return Err(format!("{file}: an .oml file name must be a valid name (it becomes the component type): `{stem}`"));
    }
    let mut p = P { s: text.as_bytes(), i: 0, line: 1, file };
    let mut out: Lines = vec![(format!("// generated from {file} by orec"), 1), ("import once \"std/dom.ore\";".into(), 1)];
    let mut components = Vec::new();

    // imports, then exactly one root element
    loop {
        p.ws();
        if p.starts("import") && p.s.get(p.i + 6).is_some_and(|c| c.is_ascii_whitespace()) {
            let l = p.line;
            p.i += 6;
            p.inline_ws();
            if p.peek() != Some(b'"') {
                return p.err("expected a quoted path: import \"Card.oml\"");
            }
            let s = p.i;
            p.skip_quoted()?;
            let path = String::from_utf8_lossy(&p.s[s + 1..p.i - 1]).into_owned();
            p.inline_ws();
            if p.peek() == Some(b';') {
                p.bump();
            }
            if let Some(name) = path.strip_suffix(".oml") {
                let name = name.rsplit('/').next().unwrap_or(name).to_string();
                components.push(name);
            }
            out.push((format!("import once \"{path}\";"), l));
            continue;
        }
        break;
    }
    let l = p.line;
    let Some(ty) = p.ident() else {
        return p.err("expected the root element, e.g. `Window {`");
    };
    let root = p.element(ty, l)?;
    p.ws();
    if p.peek().is_some() {
        return p.err("only one root element per .oml file (wrap several in an `Item { }`)");
    }
    if !root.aliases.is_empty() && root.ty == "Window" {
        return Err(format!("{file}:{}: a Window can't have `property alias` (only components can)", root.line));
    }

    let mut g = Gen { file, stem, components, body: Vec::new(), funcs: Vec::new(), k: 0 };
    let rv = g.elem(&root, "parent")?;
    g.aliases(&root)?;

    out.extend(g.funcs);
    out.push((format!("// the `{stem}` component: builds the elements, returns the root node"), root.line));
    out.push((format!("fn new_{stem}(parent_: u64) -> u64 {{"), root.line));
    out.push(("    let parent: u64 = parent_;".into(), root.line));
    out.extend(g.body);
    out.push((format!("    return {rv};"), root.line));
    out.push(("}".into(), root.line));
    if is_root {
        if root.ty != "Window" {
            return Err(format!("{file}:{}: running an .oml file directly needs a `Window` root", root.line));
        }
        out.push(("fn main() -> u64 {".into(), root.line));
        out.push((format!("    dom_run(new_{stem}(0));"), root.line));
        out.push(("    return 0;".into(), root.line));
        out.push(("}".into(), root.line));
    }
    Ok(out)
}
