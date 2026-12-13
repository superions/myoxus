// SPDX-License-Identifier: AGPL-3.0-or-later
//! Typst passes Hayagriva errors directly to its source-position formatter.
//! Keep one concrete error type and expose only the four items they consume.
//! Remove when both parents depend on yaml_serde directly.
pub use yaml_serde::{Error, from_slice, from_str, to_string};
