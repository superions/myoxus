// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pure domain value types for native collaborative Text documents (`TextDocument`).

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Maximum raw text document package size (`100 MiB`), matching `document_text_doc_packages.package_bytes`.
pub const TEXT_DOC_MAX_PACKAGE_BYTES: u64 = 100 * 1024 * 1024;

/// Maximum Yjs document state size (`32 MiB`) for native text documents.
pub const TEXT_DOC_MAX_YJS_BYTES: usize = 32 * 1024 * 1024;

/// Canonical OOXML package flavor persisted in `document_text_doc_packages.package_flavor`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextDocPackageFlavor {
  /// Standard OpenXML text document (`.docx`).
  #[default]
  Docx,
  /// Macro-enabled OpenXML text document (`.docm`).
  Docm,
  /// OpenXML text document template (`.dotx`).
  Dotx,
  /// Macro-enabled OpenXML text document template (`.dotm`).
  Dotm,
}

impl TextDocPackageFlavor {
  /// Database / wire string identifier.
  #[must_use]
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::Docx => "docx",
      Self::Docm => "docm",
      Self::Dotx => "dotx",
      Self::Dotm => "dotm",
    }
  }

  /// Parse a flavor from its database/wire representation or extension (case-insensitive).
  #[must_use]
  pub fn from_str_or_ext(value: &str) -> Option<Self> {
    match value.trim().trim_start_matches('.').to_ascii_lowercase().as_str() {
      "docx" => Some(Self::Docx),
      "docm" => Some(Self::Docm),
      "dotx" => Some(Self::Dotx),
      "dotm" => Some(Self::Dotm),
      _ => None,
    }
  }

  /// File extension without leading dot.
  #[must_use]
  pub const fn extension(self) -> &'static str {
    self.as_str()
  }

  /// Whether this flavor may retain a `vbaProject.bin` macro project.
  #[must_use]
  pub const fn allows_macros(self) -> bool {
    matches!(self, Self::Docm | Self::Dotm)
  }

  /// Whether this flavor represents a text document template (`.dotx` / `.dotm`).
  #[must_use]
  pub const fn is_template(self) -> bool {
    matches!(self, Self::Dotx | Self::Dotm)
  }
}

impl fmt::Display for TextDocPackageFlavor {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(self.as_str())
  }
}

/// Markup projection mode used by layout, preview, and PDF export.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextDocMarkupViewMode {
  /// Show all tracked insertions, deletions, and formatting revisions inline.
  #[default]
  AllMarkup,
  /// Show final text with compact change bars.
  SimpleMarkup,
  /// Show accepted final content without revision markup (always used for Public Share).
  NoMarkup,
  /// Show original pre-revision content.
  Original,
}

impl TextDocMarkupViewMode {
  /// Wire representation.
  #[must_use]
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::AllMarkup => "all_markup",
      Self::SimpleMarkup => "simple_markup",
      Self::NoMarkup => "no_markup",
      Self::Original => "original",
    }
  }

  /// Parse from snake_case or camelCase/PascalCase wire strings.
  #[must_use]
  pub fn parse(value: &str) -> Option<Self> {
    match value.trim() {
      "all_markup" | "allMarkup" | "AllMarkup" => Some(Self::AllMarkup),
      "simple_markup" | "simpleMarkup" | "SimpleMarkup" => Some(Self::SimpleMarkup),
      "no_markup" | "noMarkup" | "NoMarkup" => Some(Self::NoMarkup),
      "original" | "Original" => Some(Self::Original),
      _ => None,
    }
  }
}

impl fmt::Display for TextDocMarkupViewMode {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(self.as_str())
  }
}

/// Enforced `w:documentProtection/@w:edit` restriction mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextDocEditProtection {
  ReadOnly,
  Comments,
  TrackedChanges,
  Forms,
  FormattingOnly,
}

impl TextDocEditProtection {
  /// Parse an OOXML `w:documentProtection/@w:edit` token.
  #[must_use]
  pub fn from_ooxml(value: &str) -> Option<Self> {
    match value.trim() {
      "readOnly" => Some(Self::ReadOnly),
      "comments" => Some(Self::Comments),
      "trackedChanges" => Some(Self::TrackedChanges),
      "forms" => Some(Self::Forms),
      "none" => Some(Self::FormattingOnly),
      _ => None,
    }
  }

  /// Canonical OOXML `w:documentProtection/@w:edit` token.
  #[must_use]
  pub const fn ooxml(self) -> &'static str {
    match self {
      Self::ReadOnly => "readOnly",
      Self::Comments => "comments",
      Self::TrackedChanges => "trackedChanges",
      Self::Forms => "forms",
      Self::FormattingOnly => "none",
    }
  }
}

fn is_false(value: &bool) -> bool {
  !*value
}

/// Structured protection flags persisted in `document_text_docs.protected_flags`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TextDocProtectedFlags {
  /// Package carries XML digital signatures (`_rels/.rels` `digital-signature/origin` or `_xmlsignatures/*`).
  #[serde(skip_serializing_if = "is_false")]
  pub signed: bool,
  /// `word/settings.xml` carries `w:writeProtection`.
  #[serde(skip_serializing_if = "is_false")]
  pub write_protected: bool,
  /// Enforced `w:documentProtection` mode, if any.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub edit_restriction: Option<TextDocEditProtection>,
  /// `w:documentProtection/@w:formatting="1"` style-lock flag.
  #[serde(skip_serializing_if = "is_false")]
  pub protect_formatting: bool,
  /// Whether `w:documentProtection` carries a password hash.
  #[serde(skip_serializing_if = "is_false")]
  pub has_password_hash: bool,
}

impl TextDocProtectedFlags {
  /// Returns `true` when no signature, write-protection, or document-protection flags are active.
  #[must_use]
  pub const fn is_empty(&self) -> bool {
    !self.signed
      && !self.write_protected
      && self.edit_restriction.is_none()
      && !self.protect_formatting
      && !self.has_password_hash
  }

  /// Whether body edits (`TextDocWriteMode::BodyMutate`) must be rejected.
  ///
  /// Digital signatures, `w:writeProtection`, `readOnly`, `forms` (read-only in v1), and
  /// `comments` all block body mutations; `trackedChanges` permits edits only with active
  /// revision tracking.
  #[must_use]
  pub const fn blocks_body_mutate(&self) -> bool {
    self.signed
      || self.write_protected
      || matches!(
        self.edit_restriction,
        Some(TextDocEditProtection::ReadOnly | TextDocEditProtection::Forms | TextDocEditProtection::Comments)
      )
  }

  /// Whether comment anchor writes (`TextDocWriteMode::CommentAnchor`) are allowed.
  #[must_use]
  pub const fn allows_comment_anchor(&self) -> bool {
    !self.signed
      && !self.write_protected
      && !matches!(
        self.edit_restriction,
        Some(TextDocEditProtection::ReadOnly | TextDocEditProtection::Forms)
      )
  }

  /// Whether body edits must keep `trackRevisions` enabled and cannot accept/reject revisions.
  #[must_use]
  pub const fn requires_tracked_changes(&self) -> bool {
    matches!(self.edit_restriction, Some(TextDocEditProtection::TrackedChanges))
  }
}

/// Immutable reference to one stored text document package object in
/// `StorageObjectNamespace::TextDocPackages`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextDocPackageRef {
  pub doc_id: Uuid,
  pub package_id: Uuid,
  pub object_key: String,
  pub package_sha256: [u8; 32],
  pub package_bytes: u64,
  pub source_format: String,
  pub package_flavor: TextDocPackageFlavor,
  pub created_at: DateTime<Utc>,
}

impl TextDocPackageRef {
  /// Returns `true` when `package_bytes` is non-zero and within [`TEXT_DOC_MAX_PACKAGE_BYTES`].
  #[must_use]
  pub const fn is_valid_size(&self) -> bool {
    self.package_bytes > 0 && self.package_bytes <= TEXT_DOC_MAX_PACKAGE_BYTES
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn protected_flags_enforce_write_policy_matrix() {
    let open = TextDocProtectedFlags::default();
    assert!(open.is_empty());
    assert!(!open.blocks_body_mutate());
    assert!(open.allows_comment_anchor());
    assert!(!open.requires_tracked_changes());

    let tracked = TextDocProtectedFlags {
      edit_restriction: Some(TextDocEditProtection::TrackedChanges),
      ..Default::default()
    };
    assert!(!tracked.blocks_body_mutate());
    assert!(tracked.allows_comment_anchor());
    assert!(tracked.requires_tracked_changes());

    let comments = TextDocProtectedFlags {
      edit_restriction: Some(TextDocEditProtection::Comments),
      ..Default::default()
    };
    assert!(comments.blocks_body_mutate());
    assert!(comments.allows_comment_anchor());

    for hard in [
      TextDocProtectedFlags {
        signed: true,
        ..Default::default()
      },
      TextDocProtectedFlags {
        write_protected: true,
        ..Default::default()
      },
      TextDocProtectedFlags {
        edit_restriction: Some(TextDocEditProtection::ReadOnly),
        ..Default::default()
      },
      TextDocProtectedFlags {
        edit_restriction: Some(TextDocEditProtection::Forms),
        ..Default::default()
      },
    ] {
      assert!(hard.blocks_body_mutate());
      assert!(!hard.allows_comment_anchor());
    }

    assert_eq!(
      TextDocPackageFlavor::from_str_or_ext(".DOCM"),
      Some(TextDocPackageFlavor::Docm)
    );
    assert_eq!(TextDocPackageFlavor::from_str_or_ext("txt"), None);
  }
}
