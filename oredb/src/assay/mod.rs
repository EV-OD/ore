//! Assay: oredb's pipe query language for logs, events and mirrored
//! Postgres tables. Design: doc://ore/assay-design (section 3).
//!
//! lexer    text -> tokens
//! parser   tokens -> syntax tree (ast.rs), errors with line:column
//! explain  syntax tree -> canonical text with notes on what will run
//!
//! ```text
//! from logs{service="api"} since 1h
//! | search error -healthcheck
//! | parse logfmt
//! | stats count(), p95(took_ms) by path, bin(_time, 5m)
//! ```

pub mod ast;
pub mod error;
pub mod explain;
pub mod lexer;
pub mod parser;

#[cfg(test)]
mod tests;

pub use ast::*;
pub use error::ParseError;
pub use explain::explain;
pub use parser::{parse_query, parse_script, parse_statement};
