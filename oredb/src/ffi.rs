//! C interface, shaped for Ore's `extern fn`: every argument is an integer
//! or a pointer, at most 6 of them, and every result is 64 bits wide (Ore
//! reads the whole x0 register, so a C `int` result would leave junk in the
//! upper half).
//!
//!   m = oredb_open(conninfo, "public.orders,public.items")   0 on error
//!   op = oredb_next(m, timeout_ms)       0 none, 1 insert, 2 update, 3 delete, -1 error
//!   oredb_table(m) / oredb_key(m) / oredb_lsn(m)               the current change
//!   oredb_ncols(m)  oredb_colname(m, i)                        its table's columns
//!   oredb_value(m, which, i)       which = 0 old row, 1 new row; NULL for SQL NULL
//!   oredb_row_count(m, table)      rows currently mirrored
//!   oredb_error()                  the last error message (thread-local)
//!   oredb_close(m)
//!
//! Returned strings belong to the mirror and stay valid until the next
//! oredb_next / oredb_close.

use crate::mirror::{Change, Mirror, Op};
use std::cell::RefCell;
use std::ffi::{c_char, CStr, CString};
use std::time::Duration;

pub struct OreMirror {
    mirror: Mirror,
    current: Option<Change>,
    /// strings handed out since the last oredb_next
    strings: Vec<CString>,
}

thread_local! {
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::default());
}

fn set_error(e: impl Into<String>) {
    let s = e.into().replace('\0', " ");
    LAST_ERROR.with(|l| *l.borrow_mut() = CString::new(s).unwrap_or_default());
}

unsafe fn cstr<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    CStr::from_ptr(p).to_str().ok()
}

impl OreMirror {
    fn give(&mut self, s: &str) -> *const c_char {
        self.strings.push(CString::new(s.replace('\0', " ")).unwrap_or_default());
        self.strings.last().unwrap().as_ptr()
    }
}

/// # Safety
/// `conninfo` and `tables` must be NUL-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn oredb_open(conninfo: *const c_char, tables: *const c_char) -> *mut OreMirror {
    let (Some(conn), Some(tables)) = (cstr(conninfo), cstr(tables)) else {
        set_error("oredb_open: conninfo and tables must be UTF-8 strings");
        return std::ptr::null_mut();
    };
    let names: Vec<&str> = tables.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    match Mirror::open(conn, &names) {
        Ok(mirror) => Box::into_raw(Box::new(OreMirror { mirror, current: None, strings: Vec::new() })),
        Err(e) => {
            set_error(e);
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `m` must come from oredb_open.
#[no_mangle]
pub unsafe extern "C" fn oredb_next(m: *mut OreMirror, timeout_ms: u64) -> i64 {
    let Some(m) = m.as_mut() else { return -1 };
    m.strings.clear();
    match m.mirror.next(Duration::from_millis(timeout_ms)) {
        Ok(Some(c)) => {
            let op = match c.op {
                Op::Insert => 1,
                Op::Update => 2,
                Op::Delete => 3,
            };
            m.current = Some(c);
            op
        }
        Ok(None) => {
            m.current = None;
            0
        }
        Err(e) => {
            set_error(e);
            -1
        }
    }
}

/// # Safety
/// `m` must come from oredb_open.
#[no_mangle]
pub unsafe extern "C" fn oredb_table(m: *mut OreMirror) -> *const c_char {
    let Some(m) = m.as_mut() else { return std::ptr::null() };
    let Some(t) = m.current.as_ref().map(|c| c.table.clone()) else { return std::ptr::null() };
    m.give(&t)
}

/// The primary key (several key columns are joined with ',').
/// # Safety
/// `m` must come from oredb_open.
#[no_mangle]
pub unsafe extern "C" fn oredb_key(m: *mut OreMirror) -> *const c_char {
    let Some(m) = m.as_mut() else { return std::ptr::null() };
    let Some(k) = m.current.as_ref().map(|c| c.key.replace('\u{1f}', ",")) else { return std::ptr::null() };
    m.give(&k)
}

/// # Safety
/// `m` must come from oredb_open.
#[no_mangle]
pub unsafe extern "C" fn oredb_lsn(m: *mut OreMirror) -> *const c_char {
    let Some(m) = m.as_mut() else { return std::ptr::null() };
    let Some(l) = m.current.as_ref().map(|c| c.lsn.to_string()) else { return std::ptr::null() };
    m.give(&l)
}

/// Number of columns of the current change's table.
/// # Safety
/// `m` must come from oredb_open.
#[no_mangle]
pub unsafe extern "C" fn oredb_ncols(m: *mut OreMirror) -> u64 {
    let Some(m) = m.as_ref() else { return 0 };
    let Some(c) = m.current.as_ref() else { return 0 };
    m.mirror.columns(&c.table).map_or(0, |c| c.len() as u64)
}

/// # Safety
/// `m` must come from oredb_open.
#[no_mangle]
pub unsafe extern "C" fn oredb_colname(m: *mut OreMirror, i: u64) -> *const c_char {
    let Some(m) = m.as_mut() else { return std::ptr::null() };
    let Some(table) = m.current.as_ref().map(|c| c.table.clone()) else { return std::ptr::null() };
    let Some(name) = m.mirror.columns(&table).and_then(|c| c.get(i as usize)).cloned() else { return std::ptr::null() };
    m.give(&name)
}

/// Column `i` of the old (which = 0) or new (which = 1) row; NULL for SQL NULL.
/// # Safety
/// `m` must come from oredb_open.
#[no_mangle]
pub unsafe extern "C" fn oredb_value(m: *mut OreMirror, which: u64, i: u64) -> *const c_char {
    let Some(m) = m.as_mut() else { return std::ptr::null() };
    let Some(c) = m.current.as_ref() else { return std::ptr::null() };
    let row = if which == 0 { &c.old } else { &c.new };
    let Some(v) = row.as_ref().and_then(|r| r.get(i as usize)).cloned().flatten() else { return std::ptr::null() };
    m.give(&v)
}

/// # Safety
/// `m` must come from oredb_open; `table` a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn oredb_row_count(m: *mut OreMirror, table: *const c_char) -> u64 {
    let (Some(m), Some(t)) = (m.as_ref(), cstr(table)) else { return 0 };
    m.mirror.rows(t).map_or(0, |r| r.len() as u64)
}

#[no_mangle]
pub extern "C" fn oredb_error() -> *const c_char {
    LAST_ERROR.with(|l| l.borrow().as_ptr())
}

/// # Safety
/// `m` must come from oredb_open and not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn oredb_close(m: *mut OreMirror) {
    if !m.is_null() {
        drop(Box::from_raw(m));
    }
}
