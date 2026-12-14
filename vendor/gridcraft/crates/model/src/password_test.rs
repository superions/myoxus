use super::*;

#[test]
fn legacy_hash_matches_the_published_example() -> Result<(), Box<dyn std::error::Error>> {
    // The hash Excel writes for the password "password" (`password="83AF"`).
    assert_eq!(legacy_hash("password"), 0x83AF);
    assert!(PasswordHash::Legacy(0x83AF).verify("password")?);
    assert!(!PasswordHash::Legacy(0x83AF).verify("Password")?);
    assert_eq!(legacy_hash(""), 0xCE4B);
    Ok(())
}

#[test]
fn sha1_iterated_hash_verifies_the_correct_password() {
    // Known answer for "s3cret", salt "0123456789abcdef", spin count 10, computed outside this code.
    let h = PasswordHash::Iterated {
        algorithm: "SHA-1".into(),
        hash: "b2+ArdbduWEP3TNb+4NZg6qjkEk=".into(),
        salt: crate::b64::encode(b"0123456789abcdef"),
        spin_count: 10,
    };
    assert!(h.verify("s3cret").unwrap());
    assert!(!h.verify("s3cret ").unwrap());
}

#[test]
fn iterated_hash_verifies_and_refuses_what_it_cannot_check() -> Result<(), Box<dyn std::error::Error>> {
    let h = PasswordHash::new_sha512("s3cret", b"0123456789abcdef");
    assert!(h.verify("s3cret")?);
    assert!(!h.verify("s3cret ")?);
    assert!(matches!(&h, PasswordHash::Iterated { algorithm, spin_count: DEFAULT_SPIN_COUNT, .. } if algorithm == "SHA-512"));
    let PasswordHash::Iterated { hash, salt, .. } = h else { return Err("not an iterated hash".into()) };
    let other =
        |algorithm: &str, spin_count| PasswordHash::Iterated { algorithm: algorithm.into(), hash: hash.clone(), salt: salt.clone(), spin_count };
    assert!(!other("SHA-1", 10).verify("s3cret").unwrap());
    assert!(other("MD5", 10).verify("s3cret").is_err());
    assert!(other("SHA-512", MAX_SPIN_COUNT + 1).verify("s3cret").is_err());
    assert!(!other("SHA-256", 2).verify("s3cret")?);
    let broken = PasswordHash::Iterated { algorithm: "SHA-512".into(), hash: "!!".into(), salt: salt.clone(), spin_count: 1 };
    assert!(broken.verify("s3cret").is_err());
    let huge_salt = PasswordHash::Iterated { algorithm: "SHA-512".into(), hash, salt: "A".repeat(4 * MAX_STORED_BYTES), spin_count: 1 };
    assert!(huge_salt.verify("s3cret").is_err());
    Ok(())
}

#[test]
fn sha256_digests_verify() -> Result<(), Box<dyn std::error::Error>> {
    // SHA-256 of "abc", base64.
    let h = PasswordHash::Sha256Digest("ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=".into());
    assert_eq!(h, PasswordHash::new_sha256_digest("abc"));
    assert!(h.verify("abc")?);
    assert!(!h.verify("abd")?);
    assert!(PasswordHash::Sha256Digest("!!".into()).verify("abc").is_err());
    assert_eq!(h.excel(), None);
    assert_eq!(h.odf_key(), Some("ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="));
    Ok(())
}

#[test]
fn passwords_set_in_gridcraft_keep_both_forms() -> Result<(), Box<dyn std::error::Error>> {
    let h = PasswordHash::new_for_files("pa55", b"0123456789abcdef");
    assert_eq!(h.excel(), Some(&PasswordHash::new_sha512("pa55", b"0123456789abcdef")));
    assert_eq!(h.odf_key(), PasswordHash::new_sha256_digest("pa55").odf_key());
    assert!(h.verify("pa55")?);
    assert!(!h.verify("pass")?);
    // Each form checks the password on its own.
    assert!(h.excel().ok_or("no Excel form")?.verify("pa55")?);
    assert!(PasswordHash::Sha256Digest(h.odf_key().ok_or("no digest")?.into()).verify("pa55")?);
    // A nested `Both` (only a damaged file makes one) has no Excel form and falls back to its digest.
    let nested = PasswordHash::Both { excel: Box::new(h.clone()), odf: PasswordHash::new_sha256_digest("x").odf_key().unwrap_or("").into() };
    assert_eq!(nested.excel(), None);
    assert!(nested.verify("x")?);
    assert!(!nested.verify("pa55")?);
    // The JSON form round-trips.
    let back: PasswordHash = serde_json::from_str(&serde_json::to_string(&h)?)?;
    assert_eq!(back, h);
    Ok(())
}

/// An ordinary password set in GridCraft is saved in the shape an older GridCraft reads (its
/// `PasswordHash` had only `Legacy` and `Iterated`), and reads back with both forms.
#[test]
fn a_gridcraft_password_is_saved_so_older_versions_read_it() -> Result<(), Box<dyn std::error::Error>> {
    #[derive(Debug, PartialEq, Deserialize)]
    enum OlderPasswordHash {
        Legacy(u16),
        Iterated { algorithm: String, hash: String, salt: String, spin_count: u32 },
    }
    let both = PasswordHash::new_for_files("pa55", b"0123456789abcdef");
    let saved = serde_json::to_string(&both)?;
    let older: OlderPasswordHash = serde_json::from_str(&saved)?;
    let Some(PasswordHash::Iterated { algorithm, hash, salt, spin_count }) = both.excel().cloned() else {
        return Err("no Excel form".into());
    };
    assert_eq!(older, OlderPasswordHash::Iterated { algorithm, hash, salt, spin_count });
    // This version reads both forms back.
    let back: PasswordHash = serde_json::from_str(&saved)?;
    assert_eq!(back, both);
    assert!(back.verify("pa55")?);
    // What an older version saved still opens.
    let excel_only = PasswordHash::new_sha512("pa55", b"0123456789abcdef");
    let back: PasswordHash = serde_json::from_str(&serde_json::to_string(&excel_only)?)?;
    assert_eq!(back, excel_only);
    assert_eq!(serde_json::from_str::<PasswordHash>("{\"Legacy\":52250}")?, PasswordHash::Legacy(52250));
    // A legacy hash with a digest has no older shape and keeps its own.
    let legacy_both = PasswordHash::Both { excel: Box::new(PasswordHash::Legacy(52250)), odf: "AA==".into() };
    assert_eq!(serde_json::from_str::<PasswordHash>(&serde_json::to_string(&legacy_both)?)?, legacy_both);
    Ok(())
}
