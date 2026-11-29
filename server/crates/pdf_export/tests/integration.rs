// SPDX-License-Identifier: AGPL-3.0-or-later
//! Unified integration test entry point for `myoxus-pdf-export`.
//!
//! All integration test modules share one Cargo test binary (`autotests = false`
//! in `Cargo.toml`) and one compiled `common` helper module so Cargo links 1
//! binary instead of 10.
//!
//! When adding a new test file under `tests/`, declare it here.

#![allow(dead_code, unused_imports)]

mod common;

mod builder_blocks;
mod flavour_alias;
mod ir_roundtrip;
mod markdown_table_default_template;
mod render_coverage;
mod render_e2e;
mod render_fixtures;
mod render_v2_pdf;
mod snapshot_limits;
mod template_v2_compile_validator;
