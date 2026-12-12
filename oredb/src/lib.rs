//! oredb — mirror PostgreSQL tables from a physical streaming replica.
//!
//! "Option A": no logical decoding, no wal_level change. The library reads
//! the same physical WAL a standby streams, learns which pages each
//! committed transaction touched, and re-reads just those pages from the
//! standby with SQL (Postgres itself decodes rows, TOAST and types).
//!
//!   capture committed row changes -> events in the event store
//!   ffi     C interface for Ore (std/pgmirror.ore)
//!   mirror  the change capture: committed pages -> re-read -> row changes
//!   repl    physical replication client (START_REPLICATION PHYSICAL)
//!   wal     PostgreSQL 16 WAL decoding (pages, records, transactions)

pub mod assay;
pub mod capture;
pub mod ffi;
pub mod lsn;
pub mod mirror;
pub mod repl;
pub mod store;
pub mod wal;

pub use lsn::Lsn;
pub use mirror::{Change, Mirror, Op, Row};
