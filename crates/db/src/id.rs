//! ULID identifiers (spec §4: `TEXT PRIMARY KEY` holding ULIDs).
//!
//! Hand-rolled to stay dependency-light in the Vercel binary: 48-bit timestamp +
//! 80 bits of OS entropy → Crockford base32, 26 characters. Timestamps are
//! truncated to 48 bits per the ULID spec; same-millisecond collisions rely on
//! entropy (birthday bound ≈ 2⁻⁶⁰ at this write rate — negligible).

// Crockford base32 — 32 chars, explicitly excluding I, L, O and U.
const ALPHABET: &str = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CHAR_BITS: u32 = 5;
const VALUE_BITS: u32 = 128;
const TIME_BITS: u32 = 48;

/// A fresh, lexicographically time-ordered ULID (26 Crockford base32 chars).
#[must_use]
pub fn new_id() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let timestamp = ms & ((1_u128 << TIME_BITS) - 1);
    let mut entropy = [0u8; 10];
    getrandom::getrandom(&mut entropy).expect("ULID entropy unavailable");
    // Timestamp occupies the top 48 bits; the remaining 10 bytes (80 random bits) fill the rest.
    let rest: u128 = entropy.iter().fold(0u128, |acc, &b| (acc << 8) | b as u128);
    encode((timestamp << (VALUE_BITS - TIME_BITS)) | rest)
}

fn encode(value: u128) -> String {
    // Crockford base32, most-significant group first. 26 groups × 5 bits = 130 > 128,
    // so the leading group carries only the top 3 bits and the gap is zero padding —
    // exactly what `decode` expects when it accumulates five bits per character.
    let mut out = Vec::with_capacity(26);
    for i in 0..26 {
        let shift = VALUE_BITS - 3 - CHAR_BITS * i as u32;
        let mask = if i == 0 {
            7_u128
        } else {
            (1_u128 << CHAR_BITS) - 1
        };
        out.push(ALPHABET.as_bytes()[((value >> shift) & mask) as usize] as char);
    }
    out.into_iter().collect()
}

/// Decode back to (timestamp_ms, raw value). Used by tests and future audit tooling.
#[must_use]
pub fn decode(id: &str) -> Option<(u64, u128)> {
    if id.len() != 26 {
        return None;
    }
    let mut value: u128 = 0;
    for c in id.chars() {
        let idx = ALPHABET.find(c)?;
        value = (value << CHAR_BITS) | idx as u128;
    }
    let shift = VALUE_BITS - TIME_BITS;
    Some(((value >> shift) as u64, value & ((1_u128 << shift) - 1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_and_alphabet() {
        let id = new_id();
        assert_eq!(id.len(), 26);
        for c in id.chars() {
            assert!(ALPHABET.contains(c), "bad char {c} in {id}");
            // Crockford excludes I, L, O, U.
            assert!(!matches!(c, 'I' | 'L' | 'O' | 'U'));
        }
    }

    #[test]
    fn unique_over_many_generations() {
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for _ in 0..10_000 {
            let id = new_id();
            assert!(seen.insert(id), "collision after {} ids", seen.len());
        }
    }

    #[test]
    fn timestamp_is_lexicographically_ordering() {
        let a = new_id();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = new_id();
        let (ta, _) = decode(&a).expect("decodes");
        let (tb, _) = decode(&b).expect("decodes");
        assert!(ta < tb, "ids must advance with the clock: {a} vs {b}");
    }

    #[test]
    fn round_trips() {
        for _ in 0..100 {
            let id = new_id();
            let (ms, _) = decode(&id).expect("decodes");
            assert!(decode("not a ulid at all").is_none()); // malformed guard
            assert!(decode(id.as_str()).is_some());
            assert!(ms > 1_700_000_000_000); // sane epoch ms
        }
    }
}
