//! A physical streaming-replication client: the same connection a Postgres
//! standby opens to its upstream, so it works with wal_level = replica and
//! can read from a standby (cascading replication) without touching the
//! primary.
//!
//! Frontend messages and SCRAM-SHA-256 come from the `postgres-protocol`
//! crate; backend messages are read here (the crate's parser does not know
//! the CopyBoth mode replication uses).
//!
//! Protocol: https://www.postgresql.org/docs/16/protocol-replication.html
//!   IDENTIFY_SYSTEM                      -> system id, timeline, flush LSN
//!   START_REPLICATION PHYSICAL x/y TIMELINE t
//!     server: CopyData('w' XLogData | 'k' keepalive) ...
//!     client: CopyData('r' standby status update)

use crate::lsn::Lsn;
use bytes::{Buf, BufMut, BytesMut};
use postgres_protocol::authentication::sasl::{ChannelBinding, ScramSha256};
use postgres_protocol::message::frontend;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Connection settings, parsed from a libpq-style "key=value ..." string.
#[derive(Clone, Debug)]
pub struct ConnInfo {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Option<String>,
    pub dbname: String,
}

impl ConnInfo {
    pub fn parse(s: &str) -> Result<ConnInfo, String> {
        let mut c = ConnInfo {
            host: "127.0.0.1".into(),
            port: 5432,
            user: std::env::var("USER").unwrap_or_else(|_| "postgres".into()),
            password: None,
            dbname: String::new(),
        };
        for part in s.split_whitespace() {
            let (k, v) = part.split_once('=').ok_or_else(|| format!("bad connection setting `{part}` (want key=value)"))?;
            let v = v.trim_matches('\'').to_string();
            match k {
                "host" | "hostaddr" => c.host = v,
                "port" => c.port = v.parse().map_err(|_| format!("bad port `{v}`"))?,
                "user" => c.user = v,
                "password" => c.password = Some(v),
                "dbname" => c.dbname = v,
                _ => {} // sslmode etc. are for the SQL connection
            }
        }
        if c.dbname.is_empty() {
            c.dbname = c.user.clone();
        }
        // like libpq: a password left out of the string comes from PGPASSWORD,
        // so it need not appear on the command line (visible in `ps`)
        if c.password.is_none() {
            c.password = std::env::var("PGPASSWORD").ok().filter(|p| !p.is_empty());
        }
        Ok(c)
    }

    /// the same settings for an ordinary SQL connection (postgres crate)
    pub fn sql_conninfo(&self) -> String {
        let mut s = format!("host={} port={} user={} dbname={}", self.host, self.port, self.user, self.dbname);
        if let Some(p) = &self.password {
            s += &format!(" password={p}");
        }
        s
    }
}

pub struct IdentifySystem {
    pub system_id: String,
    pub timeline: u32,
    pub xlogpos: Lsn,
}

/// What the server streams after START_REPLICATION.
pub enum ReplMessage {
    /// WAL bytes starting at `start`
    XLogData { start: Lsn, end_of_wal: Lsn, data: bytes::Bytes },
    /// the server is alive; `reply_requested` means: answer now or be disconnected
    Keepalive { end_of_wal: Lsn, reply_requested: bool },
}

pub struct ReplConnection {
    stream: TcpStream,
    inbuf: BytesMut,
    in_copy: bool,
}

fn pg_now_micros() -> i64 {
    // microseconds since 2000-01-01, PostgreSQL's epoch
    let unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    unix.as_micros() as i64 - 946_684_800_000_000
}

impl ReplConnection {
    /// Connect with `replication=true`: a physical walsender session.
    pub fn connect(info: &ConnInfo) -> Result<ReplConnection, String> {
        let stream = TcpStream::connect((info.host.as_str(), info.port))
            .map_err(|e| format!("cannot connect to {}:{}: {e}", info.host, info.port))?;
        stream.set_nodelay(true).ok();
        let mut c = ReplConnection { stream, inbuf: BytesMut::new(), in_copy: false };
        let mut buf = BytesMut::new();
        frontend::startup_message(
            [("user", info.user.as_str()), ("replication", "true"), ("application_name", "oredb")],
            &mut buf,
        )
        .map_err(|e| e.to_string())?;
        c.send(&buf)?;
        c.authenticate(info)?;
        // parameter status / backend key data until ReadyForQuery
        loop {
            let (tag, _body) = c.read_message()?;
            if tag == b'Z' {
                break;
            }
        }
        Ok(c)
    }

    fn authenticate(&mut self, info: &ConnInfo) -> Result<(), String> {
        let password = || info.password.clone().ok_or("the server wants a password: add password=... to the connection settings");
        let mut scram: Option<ScramSha256> = None;
        loop {
            let (tag, mut body) = self.read_message()?;
            if tag != b'R' {
                return Err(format!("unexpected message `{}` during login", tag as char));
            }
            let code = body.get_i32();
            let mut out = BytesMut::new();
            match code {
                0 => return Ok(()), // AuthenticationOk
                3 => frontend::password_message(password()?.as_bytes(), &mut out).map_err(|e| e.to_string())?,
                5 => {
                    let salt: [u8; 4] = body[..4].try_into().unwrap();
                    let hashed = postgres_protocol::authentication::md5_hash(info.user.as_bytes(), password()?.as_bytes(), salt);
                    frontend::password_message(hashed.as_bytes(), &mut out).map_err(|e| e.to_string())?;
                }
                10 => {
                    // AuthenticationSASL: a list of mechanisms
                    let mechs = String::from_utf8_lossy(&body);
                    if !mechs.split('\0').any(|m| m == "SCRAM-SHA-256") {
                        return Err(format!("server offers no supported SASL mechanism ({mechs})"));
                    }
                    let s = ScramSha256::new(password()?.as_bytes(), ChannelBinding::unsupported());
                    frontend::sasl_initial_response("SCRAM-SHA-256", s.message(), &mut out).map_err(|e| e.to_string())?;
                    scram = Some(s);
                }
                11 => {
                    let s = scram.as_mut().ok_or("SASL continue without SASL start")?;
                    s.update(&body).map_err(|e| format!("SCRAM: {e}"))?;
                    frontend::sasl_response(s.message(), &mut out).map_err(|e| e.to_string())?;
                }
                12 => {
                    let s = scram.as_mut().ok_or("SASL final without SASL start")?;
                    s.finish(&body).map_err(|e| format!("SCRAM: {e}"))?;
                    continue;
                }
                other => return Err(format!("unsupported authentication method {other}")),
            }
            self.send(&out)?;
        }
    }

    fn send(&mut self, buf: &[u8]) -> Result<(), String> {
        self.stream.write_all(buf).map_err(|e| format!("write to server: {e}"))
    }

    /// Read one backend message: (tag, body). ErrorResponse becomes Err.
    fn read_message(&mut self) -> Result<(u8, BytesMut), String> {
        loop {
            if self.inbuf.len() >= 5 {
                let len = (&self.inbuf[1..5]).get_i32() as usize;
                if self.inbuf.len() > len {
                    let tag = self.inbuf[0];
                    let mut msg = self.inbuf.split_to(1 + len);
                    msg.advance(5);
                    match tag {
                        b'E' => return Err(format!("server error: {}", error_text(&msg))),
                        b'N' => continue, // NoticeResponse
                        _ => return Ok((tag, msg)),
                    }
                }
            }
            let mut chunk = [0u8; 64 * 1024];
            let n = match self.stream.read(&mut chunk) {
                Ok(0) => return Err("server closed the connection".into()),
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {
                    return Err(TIMEOUT.into())
                }
                Err(e) => return Err(format!("read from server: {e}")),
            };
            self.inbuf.extend_from_slice(&chunk[..n]);
        }
    }

    /// Run a replication command that returns rows; returns them as text.
    fn simple_query(&mut self, q: &str) -> Result<Vec<Vec<Option<String>>>, String> {
        let mut out = BytesMut::new();
        frontend::query(q, &mut out).map_err(|e| e.to_string())?;
        self.send(&out)?;
        let mut rows = Vec::new();
        loop {
            let (tag, mut body) = self.read_message()?;
            match tag {
                b'D' => {
                    let n = body.get_i16();
                    let mut row = Vec::new();
                    for _ in 0..n {
                        let len = body.get_i32();
                        if len < 0 {
                            row.push(None);
                        } else {
                            row.push(Some(String::from_utf8_lossy(&body.split_to(len as usize)).into_owned()));
                        }
                    }
                    rows.push(row);
                }
                b'Z' => return Ok(rows),
                _ => {} // RowDescription, CommandComplete
            }
        }
    }

    pub fn identify_system(&mut self) -> Result<IdentifySystem, String> {
        let rows = self.simple_query("IDENTIFY_SYSTEM")?;
        let r = rows.first().ok_or("IDENTIFY_SYSTEM returned no row")?;
        let get = |i: usize| r.get(i).cloned().flatten().unwrap_or_default();
        Ok(IdentifySystem {
            system_id: get(0),
            timeline: get(1).parse().map_err(|_| "bad timeline")?,
            xlogpos: get(2).parse()?,
        })
    }

    /// The server's version as a number, e.g. 160015 (SHOW works in a walsender).
    pub fn server_version_num(&mut self) -> Result<u32, String> {
        let rows = self.simple_query("SHOW server_version_num")?;
        let v = rows.first().and_then(|r| r.first().cloned().flatten()).ok_or("no server_version_num")?;
        v.parse().map_err(|_| format!("bad server_version_num `{v}`"))
    }

    /// The WAL format adapter for this server.
    pub fn wal_format(&mut self) -> Result<&'static dyn crate::wal::WalFormat, String> {
        crate::wal::version::for_server_version(self.server_version_num()?)
    }

    /// The server's WAL segment size (SHOW wal_segment_size works in a walsender).
    pub fn wal_segment_size(&mut self) -> Result<u64, String> {
        let rows = self.simple_query("SHOW wal_segment_size")?;
        let v = rows.first().and_then(|r| r.first().cloned().flatten()).ok_or("no wal_segment_size")?;
        let mb: u64 = v.trim_end_matches("MB").parse().map_err(|_| format!("bad wal_segment_size `{v}`"))?;
        Ok(mb * 1024 * 1024)
    }

    /// START_REPLICATION PHYSICAL: from here on, call `recv`.
    pub fn start_physical(&mut self, start: Lsn, timeline: u32, slot: Option<&str>) -> Result<(), String> {
        let slot = slot.map(|s| format!("SLOT {s} ")).unwrap_or_default();
        let mut out = BytesMut::new();
        frontend::query(&format!("START_REPLICATION {slot}PHYSICAL {start} TIMELINE {timeline}"), &mut out)
            .map_err(|e| e.to_string())?;
        self.send(&out)?;
        loop {
            let (tag, _) = self.read_message()?;
            if tag == b'W' {
                // CopyBothResponse: streaming begins
                self.in_copy = true;
                return Ok(());
            }
        }
    }

    /// The next message from the server, or None after `timeout` of silence.
    pub fn recv(&mut self, timeout: Duration) -> Result<Option<ReplMessage>, String> {
        if !self.in_copy {
            return Err("recv before start_physical".into());
        }
        self.stream.set_read_timeout(Some(timeout)).ok();
        let r = self.read_message();
        self.stream.set_read_timeout(None).ok();
        let (tag, mut body) = match r {
            Err(e) if e == TIMEOUT => return Ok(None),
            other => other?,
        };
        match tag {
            b'd' => match body.get_u8() {
                b'w' => {
                    let start = Lsn(body.get_u64());
                    let end_of_wal = Lsn(body.get_u64());
                    let _send_time = body.get_i64();
                    Ok(Some(ReplMessage::XLogData { start, end_of_wal, data: body.freeze() }))
                }
                b'k' => {
                    let end_of_wal = Lsn(body.get_u64());
                    let _send_time = body.get_i64();
                    let reply_requested = body.get_u8() != 0;
                    Ok(Some(ReplMessage::Keepalive { end_of_wal, reply_requested }))
                }
                other => Err(format!("unknown replication message `{}`", other as char)),
            },
            b'c' => Err("the server ended the replication stream (CopyDone): timeline switch or shutdown".into()),
            other => Err(format!("unexpected message `{}` while streaming", other as char)),
        }
    }

    /// Standby status update: tells the server how far we got, so it keeps
    /// the connection alive (and, with a slot, when it may recycle WAL).
    pub fn send_status(&mut self, received: Lsn, applied: Lsn) -> Result<(), String> {
        let mut msg = BytesMut::new();
        msg.put_u8(b'r');
        msg.put_u64(received.0); // written
        msg.put_u64(received.0); // flushed
        msg.put_u64(applied.0); // applied
        msg.put_i64(pg_now_micros());
        msg.put_u8(0); // no reply requested
        let mut out = BytesMut::new();
        out.put_u8(b'd');
        out.put_i32(4 + msg.len() as i32);
        out.extend_from_slice(&msg);
        self.send(&out)
    }
}

const TIMEOUT: &str = "\u{0}timeout";

/// ErrorResponse fields: 'S' severity, 'C' code, 'M' message, ...
fn error_text(body: &[u8]) -> String {
    let mut severity = "";
    let mut message = String::new();
    for field in body.split(|b| *b == 0) {
        if field.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(&field[1..]).into_owned();
        match field[0] {
            b'S' => severity = if text == "FATAL" { "FATAL" } else { "" },
            b'M' => message = text,
            _ => {}
        }
    }
    if severity.is_empty() { message } else { format!("{severity}: {message}") }
}
