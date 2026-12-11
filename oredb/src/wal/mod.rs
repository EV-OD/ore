//! Reading PostgreSQL physical WAL (wal_level = replica), versions 14+.
//!
//! version  one adapter per major version (WalFormat): what differs
//! decoder  bytes -> whole records (page headers, records across pages)
//! record   one record -> header, touched blocks, main data
//! xact     commit / abort records -> transaction + subtransactions

pub mod consts;
pub mod decoder;
pub mod record;
pub mod version;
pub mod xact;

pub use decoder::{RawRecord, WalDecodeError, WalDecoder};
pub use record::{decode_record, BlockRef, DecodedRecord, RelFileLocator};
pub use version::WalFormat;
pub use xact::{parse_xact, XactKind, XactRecord};
