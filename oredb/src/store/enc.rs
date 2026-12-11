//! Byte encoding helpers: varints, zigzag, length-prefixed bytes, and the
//! error type of the store.

use std::fmt;

#[derive(Debug)]
pub struct Error(pub String);

impl Error {
    pub fn corrupt(what: impl fmt::Display) -> Error {
        Error(format!("corrupt data: {what}"))
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error(format!("I/O error: {e}"))
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        Error(format!("catalog error: {e}"))
    }
}
impl From<String> for Error {
    fn from(s: String) -> Error {
        Error(s)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn put_uvar(o: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        o.push((v as u8) | 0x80);
        v >>= 7;
    }
    o.push(v as u8);
}

pub fn put_ivar(o: &mut Vec<u8>, v: i64) {
    put_uvar(o, ((v << 1) ^ (v >> 63)) as u64);
}

pub fn put_bytes(o: &mut Vec<u8>, b: &[u8]) {
    put_uvar(o, b.len() as u64);
    o.extend_from_slice(b);
}

/// A reader over a byte slice; every read checks bounds.
pub struct Rd<'a> {
    pub b: &'a [u8],
    pub p: usize,
}

impl<'a> Rd<'a> {
    pub fn new(b: &'a [u8]) -> Rd<'a> {
        Rd { b, p: 0 }
    }
    pub fn done(&self) -> bool {
        self.p >= self.b.len()
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.b.len() - self.p {
            return Err(Error::corrupt(format!("need {n} bytes at offset {}, have {}", self.p, self.b.len() - self.p)));
        }
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn u64le(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    pub fn f64le(&mut self) -> Result<f64> {
        Ok(f64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    pub fn uvar(&mut self) -> Result<u64> {
        let mut v: u64 = 0;
        for shift in (0..64).step_by(7) {
            let b = self.u8()?;
            v |= ((b & 0x7f) as u64) << shift;
            if b < 0x80 {
                return Ok(v);
            }
        }
        Err(Error::corrupt("varint too long"))
    }
    pub fn ivar(&mut self) -> Result<i64> {
        let u = self.uvar()?;
        Ok(((u >> 1) as i64) ^ -((u & 1) as i64))
    }
    pub fn bytes(&mut self) -> Result<&'a [u8]> {
        let n = self.uvar()? as usize;
        self.take(n)
    }
    pub fn str(&mut self) -> Result<&'a str> {
        std::str::from_utf8(self.bytes()?).map_err(|_| Error::corrupt("invalid UTF-8"))
    }
}

/// Stable 64-bit hash (FNV-1a, then a splitmix64 finish so all bits mix).
/// Stored in bloom filters on disk, so it must never change.
pub fn hash64(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            h ^= 0xff;
            h = h.wrapping_mul(0x100000001b3);
        }
        for &b in *p {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58476d1ce4e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d049bb133111eb);
    h ^ (h >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_round_trip() {
        let mut o = Vec::new();
        let vals = [0i64, 1, -1, 63, -64, 64, 1 << 40, i64::MAX, i64::MIN];
        for v in vals {
            put_ivar(&mut o, v);
        }
        put_uvar(&mut o, u64::MAX);
        put_bytes(&mut o, b"hello");
        let mut r = Rd::new(&o);
        for v in vals {
            assert_eq!(r.ivar().unwrap(), v);
        }
        assert_eq!(r.uvar().unwrap(), u64::MAX);
        assert_eq!(r.str().unwrap(), "hello");
        assert!(r.done());
        assert!(r.u8().is_err());
    }

    /// computed independently (Python) from the same FNV-1a + splitmix64 steps
    const PINNED_TIMEOUT_HASH: u64 = 0xa52160ac02e0145f;

    #[test]
    fn hash_is_stable() {
        // bloom filters on disk depend on these exact values
        assert_eq!(hash64(&[b"timeout"]), hash64(&[b"timeout"]));
        assert_ne!(hash64(&[b"a", b"b"]), hash64(&[b"ab"]));
        assert_eq!(hash64(&[b"timeout"]), PINNED_TIMEOUT_HASH);
    }
}
