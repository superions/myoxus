use super::*;

#[test]
fn xor_candidates_cut_to_fifteen_and_skip_empty() {
    assert!(xor_candidates("").is_empty());
    assert_eq!(xor_candidates("abcdefghijklmnopqrst")[0].len(), 15);
    // Not representable as single bytes: only the folded form remains.
    assert_eq!(xor_candidates("\u{4e2d}").len(), 1);
}
