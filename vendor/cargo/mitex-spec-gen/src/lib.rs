// SPDX-License-Identifier: Apache-2.0
//! Myoxus modification of MiTeX 0.2.4. Load the published command table
//! once, without an external compiler or a binary archive deserializer.
use mitex_spec::CommandSpec;
use std::sync::LazyLock;

/// Shared by the parser, converter and admission checks.
pub static DEFAULT_SPEC: LazyLock<CommandSpec> = LazyLock::new(|| {
    CommandSpec::new(serde_json::from_slice(include_bytes!("commands.json"))
        .expect("invalid bundled MiTeX specification"))
});
