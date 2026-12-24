//! Unattended-mode PIN. Stored only as salt + PBKDF2-HMAC-SHA256 hash in the local config.
//! Wrong guesses are limited: 5 failures lock unattended access for 15 minutes.

use pbkdf2::pbkdf2_hmac;
use sha2::Sha256;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const ROUNDS: u32 = 200_000;
pub const MIN_LEN: usize = 8;
const MAX_FAILS: u32 = 5;
const LOCK_SECS: u64 = 15 * 60;

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn derive(pin: &str, salt: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    pbkdf2_hmac::<Sha256>(pin.as_bytes(), salt, ROUNDS, &mut out);
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// Returns (salt_hex, hash_hex).
pub fn create(pin: &str) -> Result<(String, String), String> {
    if pin.chars().count() < MIN_LEN {
        return Err(format!("The PIN must be at least {MIN_LEN} characters."));
    }
    let salt = *uuid::Uuid::new_v4().as_bytes();
    Ok((hex(&salt), hex(&derive(pin, &salt))))
}

pub fn verify(pin: &str, salt_hex: &str, hash_hex: &str) -> bool {
    let (Some(salt), Some(expected)) = (unhex(salt_hex), unhex(hash_hex)) else { return false };
    let got = derive(pin, &salt);
    if got.len() != expected.len() {
        return false;
    }
    got.iter().zip(expected.iter()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0 // constant time
}

pub struct Lockout {
    fails: AtomicU32,
    until: AtomicU64,
}

impl Lockout {
    pub const fn new() -> Self {
        Lockout { fails: AtomicU32::new(0), until: AtomicU64::new(0) }
    }
    pub fn is_locked(&self, now: u64) -> bool {
        now < self.until.load(Ordering::SeqCst)
    }
    /// Records a wrong PIN; returns true if this failure triggered the lockout.
    pub fn record_failure(&self, now: u64) -> bool {
        if self.fails.fetch_add(1, Ordering::SeqCst) + 1 >= MAX_FAILS {
            self.fails.store(0, Ordering::SeqCst);
            self.until.store(now + LOCK_SECS, Ordering::SeqCst);
            return true;
        }
        false
    }
    pub fn reset(&self) {
        self.fails.store(0, Ordering::SeqCst);
    }
}

pub static LOCKOUT: Lockout = Lockout::new();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_and_verify() {
        let (salt, hash) = create("correct horse battery").unwrap();
        assert!(verify("correct horse battery", &salt, &hash));
        assert!(!verify("correct horse batterz", &salt, &hash));
        assert!(!verify("", &salt, &hash));
        assert!(!verify("x", "zz", "zz"));
        assert!(!hash.contains("correct"));
    }

    #[test]
    fn short_pins_rejected_and_salts_differ() {
        assert!(create("short").is_err());
        let (s1, h1) = create("long-enough-pin").unwrap();
        let (s2, h2) = create("long-enough-pin").unwrap();
        assert_ne!(s1, s2);
        assert_ne!(h1, h2);
    }

    #[test]
    fn lockout_after_repeated_failures() {
        let l = Lockout::new();
        for _ in 0..4 {
            assert!(!l.record_failure(1000));
        }
        assert!(!l.is_locked(1000));
        assert!(l.record_failure(1000));
        assert!(l.is_locked(1001));
        assert!(l.is_locked(1000 + LOCK_SECS - 1));
        assert!(!l.is_locked(1000 + LOCK_SECS));
    }
}
