// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure, zero-I/O Open Knowledge Format (OKF) v0.3 specification crate.
//!
//! This leaf crate has zero internal Myoxus crate dependencies and performs no
//! filesystem, database, or network I/O. It owns:
//!
//! - [`frontmatter`]: Strict YAML 1.2 frontmatter parsing (rejecting duplicate
//!   keys `E007` with line numbers, custom tags, non-finite floats, and
//!   excessive depth/size) and deterministic YAML 1.1/1.2-safe canonical
//!   emission with `x-myoxus-*` vendor key support.
//! - [`paths`]: Deterministic lowercase OKF slugification (`--<short-id>`
//!   collision suffix), per-depth reservation of `index.md` and `log.md`,
//!   bundle-relative path resolution, and rewriting of all 6 OKF resource path
//!   fields.
//! - [`index`]: Root `index.md` (`okf_version: "0.3"`) and subfolder `index.md`
//!   (no frontmatter `E004`) rendering and conservative prose extraction.
//! - [`log`]: Deterministic `log.md` rendering (no frontmatter `E006`,
//!   `## YYYY-MM-DD` `E005`, newest date first `W118`, heading-injection safe).
//! - [`validate`]: OKF v0.3 conformance validation aligned to `SPEC.md` §11.1
//!   error, warning, and info codes.

pub mod frontmatter;
pub mod index;
pub mod log;
pub mod paths;
pub mod validate;

pub use frontmatter::{
  FrontmatterError, MAX_FRONTMATTER_BYTES, MAX_YAML_DEPTH, ParsedMarkdownFrontmatter, SplitDocument, compose_markdown,
  emit_frontmatter_yaml, is_myoxus_vendor_key, is_vendor_key, parse_frontmatter_yaml, parse_markdown_frontmatter,
  split_frontmatter,
};
pub use index::{
  GENERATED_INDEX_END, GENERATED_INDEX_START, IndexEntry, IndexParseError, OKF_VERSION, ParsedIndex, RootIndexInput,
  SubfolderIndexInput, parse_index_md, render_root_index, render_subfolder_index,
};
pub use log::{OkfLogEntry, render_log_md, sanitize_log_segment};
pub use paths::{
  OKF_PATH_FIELDS, OkfPathPlanInput, OkfPathPlanner, PathPlanError, collect_okf_path_fields, is_external_uri,
  is_reserved_markdown_filename, normalize_bundle_path, relative_path, resolve_relative_path, rewrite_okf_path_fields,
  slugify,
};
pub use validate::{
  OkfBundleFile, OkfBundleInput, OkfFinding, OkfValidationReport, Severity, is_valid_actor, is_valid_okf_date,
  is_valid_okf_date_or_datetime, is_valid_okf_datetime, validate_bundle, validate_bundle_at,
};
