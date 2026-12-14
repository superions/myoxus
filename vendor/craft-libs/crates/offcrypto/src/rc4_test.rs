use super::*;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn md5_matches_the_rfc_1321_vectors() {
    assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(hex(&md5(b"a")), "0cc175b9c0f1b6a831c399e269772661");
    assert_eq!(hex(&md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(hex(&md5(b"message digest")), "f96b697d7cb7938d525a2f31aaf161d0");
    assert_eq!(
        hex(&md5(b"12345678901234567890123456789012345678901234567890123456789012345678901234567890")),
        "57edf4a22be3c955ac49da2e2107b67a"
    );
}

#[test]
fn rc4_matches_a_published_vector() {
    let mut d = b"Plaintext".to_vec();
    Rc4::new(b"Key").expect("a key").apply(&mut d);
    assert_eq!(hex(&d), "bbf316e8d940af0ad3");
}

#[test]
fn an_empty_key_makes_no_cipher() {
    assert!(Rc4::new(&[]).is_none());
    assert!(Rc4::new(&[0]).is_some());
}

/// An RC4 CryptoAPI header (version 4.2, 128-bit) for `password`, and the offset of its
/// EncryptionVerifier.
fn crypto_api_header(password: &str) -> (Vec<u8>, usize) {
    let mut header = Vec::new();
    for word in [H_CRYPTO_API, 0, 0x6801, 0x8004, 128, 1, 0, 0] {
        header.extend_from_slice(&word.to_le_bytes());
    }
    let mut info = Vec::new();
    info.extend_from_slice(&4u16.to_le_bytes());
    info.extend_from_slice(&2u16.to_le_bytes());
    info.extend_from_slice(&H_CRYPTO_API.to_le_bytes());
    info.extend_from_slice(&(header.len() as u32).to_le_bytes());
    info.extend_from_slice(&header);
    let v = info.len();
    let salt = [7u8; 16];
    let verifier = [3u8; 16];
    let key = Key { base: sha1(&[&salt, &utf16le(password)]), crypto_api: true, key_len: 16 };
    let mut check = [&verifier[..], &sha1(&[&verifier])].concat();
    key.cipher(0).apply(&mut check);
    info.extend_from_slice(&16u32.to_le_bytes());
    info.extend_from_slice(&salt);
    info.extend_from_slice(&check[..16]);
    info.extend_from_slice(&20u32.to_le_bytes());
    info.extend_from_slice(&check[16..]);
    (info, v)
}

#[test]
fn a_crypto_api_header_whose_flag_copies_differ_is_malformed() {
    let (mut info, _) = crypto_api_header("pw");
    assert!(Key::open(&info, "pw").is_ok(), "the header as built opens");
    // EncryptionHeader.Flags also claims fExternal, which the outer copy does not.
    info[12] |= H_EXTERNAL as u8;
    assert!(matches!(Key::open(&info, "pw"), Err(Error::Malformed(_))));
}

#[test]
fn a_crypto_api_header_cut_inside_its_verifier_hash_size_is_malformed() {
    let (info, v) = crypto_api_header("pw");
    assert!(matches!(Key::open(&info[..v + 38], "pw"), Err(Error::Malformed(_))));
}
