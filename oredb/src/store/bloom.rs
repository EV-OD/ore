//! Bloom filter over 64-bit hashes, one per block: "can this block contain
//! token X / field=value Y?". About 10 bits per distinct item and 7 probes,
//! so roughly 1% false positives.

use super::enc::{put_uvar, Rd, Result};

#[derive(Debug, Clone, PartialEq)]
pub struct Bloom {
    words: Vec<u64>,
    k: u32,
}

impl Bloom {
    pub fn with_capacity(items: usize) -> Bloom {
        let words = (items.max(1) * 10).div_ceil(64).max(1);
        Bloom { words: vec![0; words], k: 7 }
    }

    fn bits(&self) -> u64 {
        self.words.len() as u64 * 64
    }

    /// k bit positions: double hashing, mapped onto [0, bits) by
    /// multiply-shift (no power-of-two size needed)
    fn probes(&self, h: u64) -> impl Iterator<Item = u64> {
        let m = self.bits() as u128;
        let h2 = h.rotate_left(32) | 1;
        (0..self.k as u64).map(move |i| {
            let x = h.wrapping_add(i.wrapping_mul(h2)).wrapping_mul(0x9E3779B97F4A7C15);
            ((x as u128 * m) >> 64) as u64
        })
    }

    pub fn insert(&mut self, h: u64) {
        for b in self.probes(h).collect::<Vec<_>>() {
            self.words[(b / 64) as usize] |= 1 << (b % 64);
        }
    }

    pub fn contains(&self, h: u64) -> bool {
        self.probes(h).all(|b| self.words[(b / 64) as usize] & (1 << (b % 64)) != 0)
    }

    pub fn size_bytes(&self) -> usize {
        self.words.len() * 8
    }

    pub fn encode(&self, o: &mut Vec<u8>) {
        put_uvar(o, self.k as u64);
        put_uvar(o, self.words.len() as u64);
        for w in &self.words {
            o.extend_from_slice(&w.to_le_bytes());
        }
    }

    pub fn decode(r: &mut Rd) -> Result<Bloom> {
        let k = r.uvar()? as u32;
        let n = r.uvar()? as usize;
        if n == 0 || k == 0 || k > 32 {
            return Err(super::enc::Error::corrupt("bloom header"));
        }
        let mut words = Vec::with_capacity(n);
        for _ in 0..n {
            words.push(r.u64le()?);
        }
        Ok(Bloom { words, k })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::enc::hash64;

    #[test]
    fn no_false_negatives_and_few_false_positives() {
        let mut b = Bloom::with_capacity(10_000);
        for i in 0..10_000u64 {
            b.insert(hash64(&[&i.to_le_bytes()]));
        }
        for i in 0..10_000u64 {
            assert!(b.contains(hash64(&[&i.to_le_bytes()])));
        }
        let fp = (10_000..110_000u64).filter(|i| b.contains(hash64(&[&i.to_le_bytes()]))).count();
        assert!(fp < 2_000, "false positive rate {}%", fp as f64 / 1000.0);
        let mut o = Vec::new();
        b.encode(&mut o);
        assert_eq!(Bloom::decode(&mut Rd::new(&o)).unwrap(), b);
    }
}
