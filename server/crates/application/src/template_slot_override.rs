// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared allowlists, UTF-8/size bounds, and sparse JSON merge rules for
//! Mail and Standard HTML template slot overrides (`UT10-03`).
//!
//! Security boundary:
//! - `Html` overrides are strictly restricted to
//!   [`myoxus_public_render::HTML_STANDARD_EDITABLE_SLOTS`]. Security/OAuth/JS
//!   runtime assets (`mcp_oauth.html.tera`, `assets/mcp-oauth.js`,
//!   `assets/public.js`, `i18n/mcp_oauth/*.json`) are rejected fail-closed.
//! - `Mail` overrides are strictly restricted to `_layout.html`,
//!   `<lang>/_copy.json`, and `<lang>/<template>.html` for the 5 supported
//!   mail languages × [`MailTemplate::ALL`]; binary inline assets are never
//!   overridable via `template_slot_overrides`.

use myoxus_domain::template_slot_override::{
  MAX_TEMPLATE_SLOT_OVERRIDE_BYTES, TemplateSlotScope, is_canonical_slot_path,
};
use myoxus_public_render::HTML_STANDARD_EDITABLE_SLOTS;
use serde_json::{Map, Value};

use crate::ports::MailTemplate;

/// Supported mail localization codes matching the shipped mail catalog.
pub const MAIL_OVERRIDE_LANGUAGES: [&str; 5] = ["en", "de", "fr", "es", "it"];

/// Ordered list of every editable Mail template slot.
pub fn allowed_mail_override_slots() -> Vec<String> {
  let mut slots = Vec::with_capacity(1 + MAIL_OVERRIDE_LANGUAGES.len() * (1 + MailTemplate::ALL.len()));
  slots.push("_layout.html".to_owned());
  for lang in MAIL_OVERRIDE_LANGUAGES {
    slots.push(format!("{lang}/_copy.json"));
    for template in MailTemplate::ALL {
      slots.push(format!("{lang}/{}.html", template.name()));
    }
  }
  slots
}

/// Ordered list of every editable Standard HTML template slot.
pub fn allowed_html_override_slots() -> Vec<String> {
  HTML_STANDARD_EDITABLE_SLOTS
    .iter()
    .map(|slot| (*slot).to_owned())
    .collect()
}

/// Ordered list of every editable slot for `scope`.
pub fn allowed_override_slots(scope: TemplateSlotScope) -> Vec<String> {
  match scope {
    TemplateSlotScope::Mail => allowed_mail_override_slots(),
    TemplateSlotScope::Html => allowed_html_override_slots(),
  }
}

/// Returns `true` iff `slot_path` is strictly permitted for sparse override
/// under `scope`.
pub fn is_allowed_override_slot(scope: TemplateSlotScope, slot_path: &str) -> bool {
  if !is_canonical_slot_path(slot_path) {
    return false;
  }
  match scope {
    TemplateSlotScope::Html => HTML_STANDARD_EDITABLE_SLOTS.contains(&slot_path),
    TemplateSlotScope::Mail => {
      if slot_path == "_layout.html" {
        return true;
      }
      let Some((lang, rest)) = slot_path.split_once('/') else {
        return false;
      };
      if !MAIL_OVERRIDE_LANGUAGES.contains(&lang) {
        return false;
      }
      if rest == "_copy.json" {
        return true;
      }
      let Some(stem) = rest.strip_suffix(".html") else {
        return false;
      };
      MailTemplate::ALL.iter().any(|tpl| tpl.name() == stem)
    }
  }
}

/// Validate `slot_path` allowlist membership plus UTF-8, NUL, and byte-size
/// bounds for a candidate sparse override payload.
pub fn validate_slot_override_bytes<'a>(
  scope: TemplateSlotScope,
  slot_path: &str,
  bytes: &'a [u8],
) -> Result<&'a str, String> {
  if !is_allowed_override_slot(scope, slot_path) {
    return Err(format!(
      "template slot `{slot_path}` is not an editable {scope} override slot"
    ));
  }
  if bytes.is_empty() {
    return Err(format!("template slot `{slot_path}` override must not be empty"));
  }
  if bytes.len() > MAX_TEMPLATE_SLOT_OVERRIDE_BYTES {
    return Err(format!(
      "template slot `{slot_path}` override exceeds {MAX_TEMPLATE_SLOT_OVERRIDE_BYTES} byte limit"
    ));
  }
  if bytes.contains(&0) {
    return Err(format!(
      "template slot `{slot_path}` override must not contain NUL bytes"
    ));
  }
  std::str::from_utf8(bytes).map_err(|_| format!("template slot `{slot_path}` override must be valid UTF-8"))
}

/// Recursively merge a sparse JSON object override onto `base_bytes` so newly
/// introduced release keys in `_copy.json` or standard-page `i18n/*.json` are
/// inherited automatically across upgrades.
///
/// Enforces structural type compatibility against the base schema: nested
/// objects only merge with objects, strings only override strings, and string
/// arrays only override string arrays. Unknown keys or type mismatches fail
/// closed so malformed overrides cannot bypass schema contracts.
pub fn merge_sparse_json_object(base_bytes: &[u8], override_bytes: &[u8], slot_path: &str) -> Result<Vec<u8>, String> {
  let base_map: Map<String, Value> =
    serde_json::from_slice(base_bytes).map_err(|err| format!("base JSON `{slot_path}` is invalid: {err}"))?;
  let override_map: Map<String, Value> =
    serde_json::from_slice(override_bytes).map_err(|err| format!("override JSON `{slot_path}` is invalid: {err}"))?;

  let mut merged = base_map;
  merge_object_maps(&mut merged, override_map, slot_path, "")?;
  let mut out = serde_json::to_vec_pretty(&Value::Object(merged))
    .map_err(|err| format!("serialize merged JSON `{slot_path}`: {err}"))?;
  out.push(b'\n');
  Ok(out)
}

fn merge_object_maps(
  target: &mut Map<String, Value>,
  overlay: Map<String, Value>,
  slot_path: &str,
  prefix: &str,
) -> Result<(), String> {
  for (key, value) in overlay {
    let field_path = if prefix.is_empty() {
      key.clone()
    } else {
      format!("{prefix}.{key}")
    };
    let Some(base_entry) = target.get_mut(&key) else {
      return Err(format!(
        "override JSON `{slot_path}` contains unknown key `{field_path}`"
      ));
    };
    match (base_entry, value) {
      (Value::Object(base_child), Value::Object(overlay_child)) => {
        merge_object_maps(base_child, overlay_child, slot_path, &field_path)?;
      }
      (Value::String(base_str), Value::String(new_str)) => {
        *base_str = new_str;
      }
      (Value::Array(base_arr), Value::Array(new_arr)) => {
        if base_arr.iter().all(Value::is_string) && !new_arr.iter().all(Value::is_string) {
          return Err(format!(
            "override JSON `{slot_path}` key `{field_path}` must be an array of strings"
          ));
        }
        *base_arr = new_arr;
      }
      (base_val, _) => {
        let expected = match base_val {
          Value::Object(_) => "object",
          Value::String(_) => "string",
          Value::Array(_) => "array",
          Value::Bool(_) => "boolean",
          Value::Number(_) => "number",
          Value::Null => "null",
        };
        return Err(format!(
          "override JSON `{slot_path}` key `{field_path}` must be a JSON {expected}"
        ));
      }
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;
  use myoxus_public_render::HTML_SYSTEM_LOCKED_FILES;

  #[test]
  fn html_allowlist_blocks_all_system_locked_files_and_admits_standard_slots() {
    for &editable in HTML_STANDARD_EDITABLE_SLOTS {
      assert!(
        is_allowed_override_slot(TemplateSlotScope::Html, editable),
        "expected editable HTML slot `{editable}` to be allowed"
      );
    }
    for &locked in HTML_SYSTEM_LOCKED_FILES {
      assert!(
        !is_allowed_override_slot(TemplateSlotScope::Html, locked),
        "locked HTML security/runtime slot `{locked}` must be rejected fail-closed"
      );
      assert!(
        validate_slot_override_bytes(TemplateSlotScope::Html, locked, b"tamper").is_err(),
        "validate_slot_override_bytes must reject locked slot `{locked}`"
      );
    }
    assert!(!is_allowed_override_slot(
      TemplateSlotScope::Html,
      "../public_page.html.tera"
    ));
    assert!(!is_allowed_override_slot(TemplateSlotScope::Html, "arbitrary.html"));
  }

  #[test]
  fn mail_allowlist_admits_layout_copy_and_templates_and_blocks_inline_assets() {
    assert!(is_allowed_override_slot(TemplateSlotScope::Mail, "_layout.html"));
    assert!(is_allowed_override_slot(TemplateSlotScope::Mail, "de/_copy.json"));
    assert!(is_allowed_override_slot(
      TemplateSlotScope::Mail,
      "de/verify-email.html"
    ));
    assert!(is_allowed_override_slot(TemplateSlotScope::Mail, "it/welcome.html"));
    assert_eq!(
      allowed_mail_override_slots().len(),
      1 + 5 * (1 + MailTemplate::ALL.len())
    );

    for forbidden in [
      "assets/product-mark.png",
      "assets/inter-regular-latin.woff2",
      "assets/inter-OFL.txt",
      "ja/welcome.html",
      "de/nonexistent.html",
      "../_layout.html",
    ] {
      assert!(
        !is_allowed_override_slot(TemplateSlotScope::Mail, forbidden),
        "mail slot `{forbidden}` must be rejected"
      );
    }
  }

  #[test]
  fn sparse_json_merge_preserves_new_release_keys_and_overrides_specified_keys() {
    let base = br#"{"greeting":"Hello","keyFallback":"MCP API key","nested":{"a":"1","b":"2"},"months":["Jan","Feb"]}"#;
    let sparse = br#"{"greeting":"Hallo","nested":{"b":"custom"}}"#;
    let merged_bytes = merge_sparse_json_object(base, sparse, "de/_copy.json").unwrap();
    let merged: Value = serde_json::from_slice(&merged_bytes).unwrap();
    assert_eq!(merged["greeting"], "Hallo");
    assert_eq!(merged["keyFallback"], "MCP API key");
    assert_eq!(merged["nested"]["a"], "1");
    assert_eq!(merged["nested"]["b"], "custom");

    // Structural mismatches and unknown keys fail closed.
    assert!(merge_sparse_json_object(base, br#"{"nested":"not-an-object"}"#, "de/_copy.json").is_err());
    assert!(merge_sparse_json_object(base, br#"{"nested":{"a":42}}"#, "de/_copy.json").is_err());
    assert!(merge_sparse_json_object(base, br#"{"unknownKey":"x"}"#, "de/_copy.json").is_err());
    assert!(merge_sparse_json_object(base, br#"{"months":[1,2]}"#, "i18n/de.json").is_err());
  }
}
