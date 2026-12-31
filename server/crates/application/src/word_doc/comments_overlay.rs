// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Postgres comment overlay applied during `materialize.rs` `.docx` export and
//! comment-balloon layout (pre-wired Wave 2 stub; full implementation owned by `WD-10b`).

use super::materialize::{WordDocCommentsOverlay, WordDocMaterializeError};

/// No-op overlay stub until `WD-10b` wires live Postgres comments into `.docx` materialization.
#[derive(Debug, Default, Clone)]
pub struct NoopWordDocCommentsOverlay;

impl WordDocCommentsOverlay for NoopWordDocCommentsOverlay {
  fn apply(&mut self, _doc: &mut craft_wordmodel::Document) -> Result<(), WordDocMaterializeError> {
    Ok(())
  }
}
