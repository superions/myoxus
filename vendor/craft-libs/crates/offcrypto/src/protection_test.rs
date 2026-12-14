use super::PasswordCheck::{Correct, Incorrect, Unsupported};
use super::*;

#[test]
fn password_hash_round_trip() {
    let h = hash_password("s3cret", 1000).unwrap();
    assert_eq!((h.algorithm_name, h.spin_count), ("SHA-512", 1000));
    let spin = h.spin_count.to_string();
    let check = |algorithm: &str, hash: &str, password: &str| check_password_hash(algorithm, hash, Some(&h.salt_value), Some(&spin), password);
    assert_eq!(check(h.algorithm_name, &h.hash_value, "s3cret"), Correct);
    assert_eq!(check("SHA512", &format!(" {} ", h.hash_value), "s3cret"), Correct, "as SpreadsheetML spells it, with stray spaces");
    assert_eq!(check(h.algorithm_name, &h.hash_value, "S3cret"), Incorrect);
    // Damaged values and unknown algorithms are refused, never accepted.
    assert_eq!(check(h.algorithm_name, "not base64!", "s3cret"), Unsupported);
    assert_eq!(check("WHIRLPOOL", &h.hash_value, "s3cret"), Unsupported);
    assert_eq!(check("SHA-256", &h.hash_value, "s3cret"), Unsupported, "a hash of the wrong length");
    assert_eq!(check_password_hash("SHA-512", &h.hash_value, Some("!"), Some(&spin), "s3cret"), Unsupported);
    assert_eq!(check_password_hash("SHA-512", &h.hash_value, Some(&h.salt_value), Some("10000001"), "s3cret"), Unsupported);
    assert_eq!(check_password_hash("SHA-512", &h.hash_value, Some(&h.salt_value), Some("-1"), "s3cret"), Unsupported);
    // A missing salt is empty and a missing spin count is 0: a different hash, not a match.
    assert_eq!(check_password_hash("SHA-512", &h.hash_value, None, None, "s3cret"), Incorrect);
    // The spin count is capped, and unusable passwords are refused.
    assert!(matches!(hash_password("", 1), Err(Error::BadPassword(_))));
}

/// The worked example of ECMA-376 Part 4 §14.8.1: "Example" gives the key 0x64CEED7E, hashed
/// as "7EEDCE64".
#[test]
fn legacy_key_matches_the_specification_example() {
    assert_eq!(legacy_key("Example"), 0x64CE_ED7E);
    assert_eq!(legacy_key_hex("Example").as_str(), "7EEDCE64");
    assert_eq!(legacy_key(""), 0);
    // A leading BOM is dropped; only the first 15 characters count.
    assert_eq!(legacy_key("\u{FEFF}Example"), 0x64CE_ED7E);
    assert_eq!(legacy_key("abcdefghijklmnopq"), legacy_key("abcdefghijklmno"));
    assert_ne!(legacy_key("abcdefghijklmno"), legacy_key("abcdefghijklmn"));
}

/// SHA-1 of the salt 00 01 … 0F and "7EEDCE64" as UTF-16LE, iterated 100,000 times,
/// computed independently from the specification's stages.
const KNOWN_LEGACY_SHA1: &str = "pEWelKoH6SVpvMmyPAJ8bHA/g/s=";

#[test]
fn legacy_hash_is_verified() {
    let check = |sid: u32, spin: &str, password: &str| {
        check_legacy_password_hash(sid, KNOWN_LEGACY_SHA1, Some("AAECAwQFBgcICQoLDA0ODw=="), Some(spin), password)
    };
    assert_eq!(check(4, "100000", "Example"), Correct);
    assert_eq!(check(4, "100000", "example"), Incorrect);
    assert_eq!(check(4, "100000", ""), Incorrect);
    // MD5 and the other algorithms that are not implemented, and hostile spin counts: refused.
    assert_eq!(check(3, "100000", "Example"), Unsupported);
    assert_eq!(check(4, "4294967295", "Example"), Unsupported);
    assert_eq!(check(4, "-1", "Example"), Unsupported);
}
