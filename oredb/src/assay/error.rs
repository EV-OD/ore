//! Parse errors with line:column, the source line and a caret.

use std::fmt;

#[derive(Debug, Clone)]
pub struct ParseError {
    pub msg: String,
    pub hint: Option<String>,
    /// 1-based
    pub line: usize,
    /// 1-based, in characters
    pub col: usize,
    /// the source line, and how many characters to underline
    pub source_line: String,
    pub width: usize,
}

impl ParseError {
    pub fn at(src: &str, start: usize, end: usize, msg: impl Into<String>) -> ParseError {
        let start = start.min(src.len());
        let line_begin = src[..start].rfind('\n').map_or(0, |p| p + 1);
        let line_end = src[start..].find('\n').map_or(src.len(), |p| start + p);
        let line = src[..start].matches('\n').count() + 1;
        let col = src[line_begin..start].chars().count() + 1;
        let end = end.clamp(start, line_end);
        let width = src[start..end].chars().count().max(1);
        ParseError { msg: msg.into(), hint: None, line, col, source_line: src[line_begin..line_end].to_string(), width }
    }

    pub fn hint(mut self, h: impl Into<String>) -> ParseError {
        self.hint = Some(h.into());
        self
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        writeln!(f, "error at {}:{}: {}", self.line, self.col, self.msg)?;
        let gutter = format!("{} | ", self.line);
        writeln!(f, "{gutter}{}", self.source_line)?;
        write!(f, "{}{}", " ".repeat(gutter.len() + self.col - 1), "^".repeat(self.width))?;
        if let Some(h) = &self.hint {
            write!(f, "\nhint: {h}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ParseError {}
