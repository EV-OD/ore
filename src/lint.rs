//! Warnings: honest assembly has sharp edges; point at them.
//!
//! The big one: parameters arrive in r0..r5, and r0..r5 are caller-saved,
//! so *any* call may overwrite them. Reading a parameter after a call is
//! almost always a bug:
//!
//!   fn puts(s: *u8) {
//!       putc([s]);
//!       s += 1;          // warning: s (r0) was overwritten by putc()
//!
//! The analysis walks each function in order. Branches are merged, and loop
//! bodies are walked twice so a call at the bottom of a loop is noticed by
//! a read at the top on the next iteration.

use crate::ast::*;
use std::collections::{HashMap, HashSet};

pub struct Warning {
    pub line: usize,
    pub call_line: usize,
    pub msg: String,
}

#[derive(Clone, Default)]
struct State {
    /// tracked name -> (call line, callee) that may have clobbered it
    clobbered: HashMap<String, (usize, String)>,
    /// names still referring to an argument register
    tracked: HashMap<String, usize>,
}

struct Lint<'a> {
    st: State,
    warned: HashSet<String>,
    out: &'a mut Vec<Warning>,
    intrinsics: &'a [&'a str],
}

pub fn check(items: &[Item], intrinsics: &[&str]) -> Vec<Warning> {
    let mut out = Vec::new();
    for it in items {
        let Item::Fn(f) = it else { continue };
        if f.naked {
            continue;
        }
        let mut l = Lint { st: State::default(), warned: HashSet::new(), out: &mut out, intrinsics };
        for (i, (p, _)) in f.params.iter().enumerate() {
            l.st.tracked.insert(p.clone(), i);
        }
        l.block(&f.body);
    }
    out
}

impl Lint<'_> {
    fn block(&mut self, b: &[Stmt]) {
        for s in b {
            self.stmt(s);
        }
    }

    fn branches(&mut self, arms: &[&[Stmt]], has_else: bool) {
        let before = self.st.clone();
        let mut merged = if has_else { None } else { Some(before.clone()) };
        for a in arms {
            self.st = before.clone();
            self.block(a);
            // a branch that leaves (return/break/continue) never reaches the code after the if
            if matches!(a.last().map(|s| &s.kind), Some(StmtKind::Return(_) | StmtKind::Break | StmtKind::Continue)) {
                continue;
            }
            merged = Some(match merged {
                None => self.st.clone(),
                Some(mut m) => {
                    m.clobbered.extend(self.st.clobbered.clone());
                    m.tracked.retain(|k, _| self.st.tracked.contains_key(k));
                    m
                }
            });
        }
        self.st = merged.unwrap_or(before);
    }

    fn looped(&mut self, body: &[Stmt]) {
        self.block(body);
        self.block(body); // second pass: effects of the previous iteration
    }

    fn untrack(&mut self, name: &str) {
        self.st.tracked.remove(name);
        self.st.clobbered.remove(name);
    }

    fn write(&mut self, target: &Expr) {
        match &target.kind {
            ExprKind::Name(n) => {
                self.st.clobbered.remove(n); // a fresh value
            }
            _ => self.expr(target),
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Reg { name, init, .. } | StmtKind::Let { name, init, .. } => {
                if let Some(e) = init {
                    self.expr(e);
                }
                self.untrack(name); // shadowed by a new variable
            }
            StmtKind::Assign { target, op, value } => {
                self.expr(value);
                if op.is_some() {
                    self.expr(target);
                }
                self.write(target);
            }
            StmtKind::MultiAssign { targets, value } => {
                self.expr(value);
                for t in targets {
                    self.write(t);
                }
            }
            StmtKind::Expr(e) => self.expr(e),
            StmtKind::Cmp(a, b) | StmtKind::Test(a, b) => {
                self.expr(a);
                self.expr(b);
            }
            StmtKind::If { cond, then, els } => {
                self.expr(cond);
                match els {
                    Some(e) => self.branches(&[then, e], true),
                    None => self.branches(&[then], false),
                }
            }
            StmtKind::Match { scrut, arms } => {
                self.expr(scrut);
                let bodies: Vec<&[Stmt]> = arms.iter().map(|a| a.body.as_slice()).collect();
                let has_default = arms.iter().any(|a| a.pats.iter().any(|p| matches!(p, Pat::Default)));
                self.branches(&bodies, has_default);
            }
            StmtKind::While { cond, body } => {
                self.expr(cond);
                self.looped(body);
                self.expr(cond);
            }
            StmtKind::Loop(body) => self.looped(body),
            StmtKind::For { var, start, end, body } => {
                self.expr(start);
                self.untrack(var);
                self.expr(end);
                self.looped(body);
            }
            StmtKind::Repeat { count, body } => {
                self.expr(count);
                self.looped(body);
            }
            StmtKind::Return(vals) => {
                for v in vals {
                    self.expr(v);
                }
            }
            StmtKind::Block(b) | StmtKind::Seq(b) => self.block(b),
            StmtKind::Break | StmtKind::Continue | StmtKind::Asm(_) => {}
        }
    }

    fn call(&mut self, name: &str, line: usize) {
        for n in self.st.tracked.keys() {
            self.st.clobbered.insert(n.clone(), (line, name.to_string()));
        }
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Name(n) => {
                if let (Some(&reg), Some((cl, callee))) = (self.st.tracked.get(n), self.st.clobbered.get(n)) {
                    if self.warned.insert(n.clone()) {
                        self.out.push(Warning {
                            line: e.line,
                            call_line: *cl,
                            msg: format!(
                                "`{n}` lives in r{reg}, which the call to `{callee}` may have overwritten (r0..r5 are caller-saved); \
                                 copy it into a `reg` before the call"
                            ),
                        });
                    }
                }
            }
            ExprKind::Call(n, args) => {
                for a in args {
                    self.expr(a);
                }
                if !self.intrinsics.contains(&n.as_str()) {
                    self.call(n, e.line);
                }
            }
            ExprKind::CallPtr(f, args) => {
                self.expr(f);
                for a in args {
                    self.expr(a);
                }
                self.call("(function pointer)", e.line);
            }
            ExprKind::Mem(_, a) | ExprKind::Unary(_, a) | ExprKind::Cast(a, _) | ExprKind::AddrOf(a) | ExprKind::Field(a, _) => {
                self.expr(a)
            }
            ExprKind::Binary(_, a, b) => {
                self.expr(a);
                self.expr(b);
            }
            ExprKind::Bits(a, b, c) => {
                self.expr(a);
                self.expr(b);
                self.expr(c);
            }
            ExprKind::Int(_) | ExprKind::Str(_) | ExprKind::Phys(_) | ExprKind::SizeOf(_) | ExprKind::InAcc => {}
        }
    }
}
