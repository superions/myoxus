#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

//! Shared headless text processing for Craft crates (Myoxus vendored subset without egui/craft-ui).
#![warn(missing_docs)]

pub mod embed;

#[cfg(feature = "positioned")]
pub mod positioned;

#[cfg(feature = "bidi")]
pub mod bidi;
#[cfg(feature = "find")]
pub mod find;
#[cfg(all(test, feature = "find"))]
pub(crate) mod find_tests;
#[cfg(feature = "hyphen")]
pub mod hyphen;
pub mod linebreak;
pub mod lists;
#[cfg(test)]
pub(crate) mod lists_tests;
pub mod quotes;
#[cfg(feature = "segment")]
pub mod segment;
#[cfg(feature = "spell")]
pub mod spell;
#[cfg(all(test, feature = "spell"))]
pub(crate) mod spell_tests;
pub mod styles;

/// Paragraph-wide line composition with stateful line measurement.
pub mod composer;
