//! Excel-compatible password hashes for protection (ECMA-376 Part 1 §18.2.29 and §18.3.1.66
//! attribute sets): the legacy 16-bit hash (`password="CC1A"`) and the iterated, salted hash
//! (`algorithmName`, `hashValue`, `saltValue`, `spinCount`); and the unsalted SHA-256 digest
//! OpenDocument stores (`table:protection-key`). A sheet or workbook password set in GridCraft
//! keeps both an Excel form and the SHA-256 one, so it survives saving in either format (edit
//! ranges keep only the Excel form). Protection is a convenience, not security, but verification
//! really checks the password: an unsupported variant is refused, never accepted.

use serde::{Deserialize, Serialize};
use sha2::Digest;

/// Excel's default spin count for new passwords.
pub const DEFAULT_SPIN_COUNT: u32 = 100_000;
/// Largest spin count accepted when verifying (the documented maximum); a file asking for more
/// would only make verification hang.
pub const MAX_SPIN_COUNT: u32 = 10_000_000;
/// Largest decoded hash or salt accepted from a file (a SHA-512 hash is 64 bytes, Excel's salts
/// 16); anything longer is damaged, and decoding it would only allocate.
const MAX_STORED_BYTES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "StoredHash", into = "StoredHash")]
pub enum PasswordHash {
    /// The legacy 16-bit hash.
    Legacy(u16),
    /// An iterated, salted hash as stored in the file: algorithm name, base64 hash and salt.
    Iterated { algorithm: String, hash: String, salt: String, spin_count: u32 },
    /// The base64 SHA-256 digest of the password's UTF-8 bytes, unsalted: the form OpenDocument
    /// stores in `table:protection-key` (ODF 1.3 part 3 §19.701) when
    /// `table:protection-key-digest-algorithm` (§19.702) names SHA-256. A writer writes both
    /// attributes; a key under any other or no digest algorithm is not this form.
    Sha256Digest(String),
    /// A password set in GridCraft, kept in the form each file format stores: Excel's hash
    /// (which verifies it) and the SHA-256 digest.
    Both { excel: Box<PasswordHash>, odf: String },
}

/// How a [`PasswordHash`] is saved in a GridCraft JSON workbook. A password set in GridCraft
/// (`Both` with an iterated Excel form, the usual case) is saved in the `Iterated` shape older
/// GridCraft versions read, with the SHA-256 digest in an extra `odf` field they ignore, so an
/// ordinary Protect Sheet or Protect Workbook doesn't make a workbook unreadable to them. The
/// shapes older versions don't know (`Sha256Digest`, and `Both` over a legacy hash) come only
/// from OpenDocument files, which those versions can't open either.
#[derive(Serialize, Deserialize)]
enum StoredHash {
    Legacy(u16),
    Iterated {
        algorithm: String,
        hash: String,
        salt: String,
        spin_count: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        odf: Option<String>,
    },
    Sha256Digest(String),
    Both {
        excel: Box<PasswordHash>,
        odf: String,
    },
}

impl From<StoredHash> for PasswordHash {
    fn from(s: StoredHash) -> PasswordHash {
        match s {
            StoredHash::Legacy(h) => PasswordHash::Legacy(h),
            StoredHash::Iterated { algorithm, hash, salt, spin_count, odf } => {
                let iterated = PasswordHash::Iterated { algorithm, hash, salt, spin_count };
                match odf {
                    Some(odf) => PasswordHash::Both { excel: Box::new(iterated), odf },
                    None => iterated,
                }
            }
            StoredHash::Sha256Digest(k) => PasswordHash::Sha256Digest(k),
            StoredHash::Both { excel, odf } => PasswordHash::Both { excel, odf },
        }
    }
}

impl From<PasswordHash> for StoredHash {
    fn from(h: PasswordHash) -> StoredHash {
        match h {
            PasswordHash::Legacy(h) => StoredHash::Legacy(h),
            PasswordHash::Iterated { algorithm, hash, salt, spin_count } => StoredHash::Iterated { algorithm, hash, salt, spin_count, odf: None },
            PasswordHash::Sha256Digest(k) => StoredHash::Sha256Digest(k),
            PasswordHash::Both { excel, odf } => match *excel {
                PasswordHash::Iterated { algorithm, hash, salt, spin_count } => {
                    StoredHash::Iterated { algorithm, hash, salt, spin_count, odf: Some(odf) }
                }
                excel => StoredHash::Both { excel: Box::new(excel), odf },
            },
        }
    }
}

impl PasswordHash {
    /// A SHA-512 hash with Excel's default spin count, for a new password.
    pub fn new_sha512(password: &str, salt: &[u8]) -> PasswordHash {
        let hash = iterated::<sha2::Sha512>(password, salt, DEFAULT_SPIN_COUNT);
        PasswordHash::Iterated {
            algorithm: "SHA-512".into(),
            hash: crate::b64::encode(&hash),
            salt: crate::b64::encode(salt),
            spin_count: DEFAULT_SPIN_COUNT,
        }
    }

    /// A SHA-256 digest of a new password (the form OpenDocument stores).
    pub fn new_sha256_digest(password: &str) -> PasswordHash {
        PasswordHash::Sha256Digest(sha256_digest(password))
    }

    /// A new password in every form a file keeps: Excel's (SHA-512, salted) and the SHA-256
    /// digest, so it survives saving in either format.
    pub fn new_for_files(password: &str, salt: &[u8]) -> PasswordHash {
        PasswordHash::Both { excel: Box::new(PasswordHash::new_sha512(password, salt)), odf: sha256_digest(password) }
    }

    /// The hash as Excel stores it, if it has that form. Not recursive: a `Both` read from a
    /// damaged file that nests another `Both` has no Excel form.
    pub fn excel(&self) -> Option<&PasswordHash> {
        match self {
            PasswordHash::Legacy(_) | PasswordHash::Iterated { .. } => Some(self),
            PasswordHash::Sha256Digest(_) => None,
            PasswordHash::Both { excel, .. } => match excel.as_ref() {
                h @ (PasswordHash::Legacy(_) | PasswordHash::Iterated { .. }) => Some(h),
                PasswordHash::Sha256Digest(_) | PasswordHash::Both { .. } => None,
            },
        }
    }

    /// The SHA-256 digest (base64), if it has that form.
    pub fn odf_key(&self) -> Option<&str> {
        match self {
            PasswordHash::Sha256Digest(k) | PasswordHash::Both { odf: k, .. } => Some(k),
            PasswordHash::Legacy(_) | PasswordHash::Iterated { .. } => None,
        }
    }

    /// Whether `password` matches. `Err` when the hash can't be checked (unsupported algorithm,
    /// broken base64, spin count over [`MAX_SPIN_COUNT`]).
    pub fn verify(&self, password: &str) -> Result<bool, String> {
        match self {
            PasswordHash::Legacy(h) => Ok(legacy_hash(password) == *h),
            // Checked through its Excel form (one level only: see `excel`), else its digest.
            PasswordHash::Both { odf, .. } => match self.excel() {
                Some(excel) => excel.verify(password),
                None => verify_sha256_digest(odf, password),
            },
            PasswordHash::Sha256Digest(hash) => verify_sha256_digest(hash, password),
            PasswordHash::Iterated { algorithm, hash, salt, spin_count } => {
                if algorithm.is_empty() {
                    return Err("the stored password hash is damaged".into());
                }
                if *spin_count > MAX_SPIN_COUNT {
                    return Err(format!("the password uses a spin count of {spin_count}, more than the {MAX_SPIN_COUNT} allowed"));
                }
                let (Some(want), Some(salt)) =
                    (crate::b64::decode_limited(hash, MAX_STORED_BYTES), crate::b64::decode_limited(salt, MAX_STORED_BYTES))
                else {
                    return Err("the stored password hash is damaged".into());
                };
                let got = match algorithm.to_ascii_uppercase().replace('_', "-").as_str() {
                    "SHA-1" => iterated::<sha1::Sha1>(password, &salt, *spin_count),
                    "SHA-512" => iterated::<sha2::Sha512>(password, &salt, *spin_count),
                    "SHA-384" => iterated::<sha2::Sha384>(password, &salt, *spin_count),
                    "SHA-256" => iterated::<sha2::Sha256>(password, &salt, *spin_count),
                    _ => return Err(format!("passwords hashed with {algorithm} aren't supported")),
                };
                Ok(got == want)
            }
        }
    }
}

/// The base64 SHA-256 digest of `password`'s UTF-8 bytes.
fn sha256_digest(password: &str) -> String {
    crate::b64::encode(&sha2::Sha256::digest(password.as_bytes()))
}

fn verify_sha256_digest(hash: &str, password: &str) -> Result<bool, String> {
    let want = crate::b64::decode_limited(hash, 64).ok_or_else(|| "the stored password hash is damaged".to_string())?;
    Ok(sha2::Sha256::digest(password.as_bytes()).as_slice() == want.as_slice())
}

/// A 16-byte salt derived from `seed` (callers mix in what varies: names, a counter, the clock).
pub fn salt_from(seed: &[u8]) -> [u8; 16] {
    let h = sha2::Sha512::digest(seed);
    std::array::from_fn(|i| h[i])
}

/// The legacy 16-bit password hash: each UTF-16 unit contributes its low byte (its high byte
/// when the low one is zero), folded in from the last character with a 15-bit rotation, then
/// the length and the constant `0xCE4B`.
pub fn legacy_hash(password: &str) -> u16 {
    let bytes: Vec<u16> = password.encode_utf16().map(|u| if u & 0xFF != 0 { u & 0xFF } else { u >> 8 }).collect();
    let rotate = |v: u16| ((v >> 14) & 1) | ((v << 1) & 0x7FFF);
    let mut h: u16 = 0;
    for b in bytes.iter().rev() {
        h = rotate(h) ^ b;
    }
    h = rotate(h) ^ (bytes.len() as u16);
    h ^ 0xCE4B
}

/// H0 = H(salt + UTF-16LE password); Hn = H(Hn-1 + n as 32-bit little-endian), `spin` times.
fn iterated<D: Digest>(password: &str, salt: &[u8], spin: u32) -> Vec<u8> {
    let mut d = D::new();
    d.update(salt);
    for u in password.encode_utf16() {
        d.update(u.to_le_bytes());
    }
    let mut h = d.finalize().to_vec();
    for i in 0..spin {
        let mut d = D::new();
        d.update(&h);
        d.update(i.to_le_bytes());
        h = d.finalize().to_vec();
    }
    h
}

#[cfg(test)]
#[path = "password_test.rs"]
mod tests;
