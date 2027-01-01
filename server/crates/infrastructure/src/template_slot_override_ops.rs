// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared ZIP export/import, sparse-skip reconciliation, slot inspection, and
//! HTML/Mail sample preview helpers for `template_slot_overrides` (`UT10-04`).
//!
//! Consumed by Admin GraphQL (`template_slot_overrides.rs`), Admin REST export
//! (`GET /api/admin/templates/slots/{scope}/export`), and `myoxus-cli templates
//! overrides` so validation, sparse-skip semantics, and fail-closed security
//! boundaries stay identical across all three surfaces.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Write};

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use myoxus_application::template_slot_override::{
  allowed_override_slots, is_allowed_override_slot, merge_sparse_json_object, validate_slot_override_bytes,
};
use myoxus_domain::template_slot_override::{
  MAX_TEMPLATE_SLOT_OVERRIDE_BYTES, TemplateSlotDiagnostic, TemplateSlotScope, TemplateSlotStatus,
  is_canonical_slot_path,
};
use myoxus_public_render::response_pages::{
  RsvpPageContext, RsvpPageState, WorkspacePageContext, render_rsvp_page, render_workspace_page,
};
use myoxus_public_render::{
  Block, Document, DocumentBadge, HTML_STANDARD_EDITABLE_SLOTS, HtmlRenderOptions, HtmlRenderer, InlineText,
  PrivateHtmlRenderOptions, PublicBreadcrumb, PublicDocIr, PublicList, PublicListItem, PublicListKind,
  PublicSiteShellOptions, SocialCardInput, SocialCardTheme, render_document_html, render_private_document_html,
  render_social_card_svg,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

/// Maximum accepted `.zip` archive size for sparse slot imports (16 MiB).
pub const MAX_SLOT_IMPORT_ZIP_BYTES: usize = 16 * 1024 * 1024;

/// Export variant for `GET /api/admin/templates/slots/{scope}/export` and CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateSlotExportVariant {
  /// Pure immutable system defaults from the shipped feature bundle.
  System,
  /// Effective merged files currently served (system defaults + active overrides).
  Effective,
}

impl TemplateSlotExportVariant {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::System => "system",
      Self::Effective => "effective",
    }
  }

  pub fn parse(raw: &str) -> Result<Self, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
      "system" => Ok(Self::System),
      "effective" => Ok(Self::Effective),
      other => Err(format!(
        "unknown export variant `{other}` (expected `system` or `effective`)"
      )),
    }
  }
}

/// Deterministic canonical ZIP archive of editable template slots.
#[derive(Debug, Clone)]
pub struct ExportedTemplateSlotsZip {
  pub filename: String,
  pub bytes: Vec<u8>,
  pub sha256: String,
  pub file_count: usize,
}

/// Outcome of a transactional sparse ZIP import.
#[derive(Debug, Clone)]
pub struct TemplateSlotZipImportSummary {
  pub imported_count: usize,
  pub skipped_unchanged_count: usize,
  pub deleted_count: usize,
  pub active_override_count: usize,
  pub imported_slots: Vec<String>,
  pub deleted_slots: Vec<String>,
}

/// Slot content bundle for side-by-side inspection/editing in Admin UI.
#[derive(Debug, Clone)]
pub struct TemplateSlotContentBundle {
  pub diagnostic: TemplateSlotDiagnostic,
  pub system_content: String,
  pub effective_content: String,
  pub override_content: Option<String>,
}

/// Deterministic sample preview result for an HTML standard-page slot.
#[derive(Debug, Clone)]
pub struct HtmlSlotPreviewResult {
  pub valid: bool,
  pub error: Option<String>,
  pub html: Option<String>,
  pub content_type: Option<String>,
}

/// Deterministic sample preview result for a Mail template slot.
#[derive(Debug, Clone)]
pub struct MailSlotPreviewResult {
  pub valid: bool,
  pub error: Option<String>,
  pub subject: Option<String>,
  pub html: Option<String>,
  pub text: Option<String>,
}

/// Categorize an editable slot path into its UI/diagnostic group and optional locale.
pub fn slot_group_and_locale(scope: TemplateSlotScope, slot_path: &str) -> (&'static str, Option<String>) {
  match scope {
    TemplateSlotScope::Mail => {
      if slot_path == "_layout.html" {
        ("layout", None)
      } else if let Some((lang, rest)) = slot_path.split_once('/') {
        let group = if rest == "_copy.json" { "copy" } else { "template" };
        (group, Some(lang.to_owned()))
      } else {
        ("template", None)
      }
    }
    TemplateSlotScope::Html => {
      if slot_path == "assets/public.css" {
        ("stylesheet", None)
      } else if slot_path == "social_card.svg.tera" {
        ("social_card", None)
      } else if let Some(lang) = slot_path
        .strip_prefix("i18n/")
        .and_then(|rest| rest.strip_suffix(".json"))
      {
        ("i18n", Some(lang.to_owned()))
      } else {
        ("page", None)
      }
    }
  }
}

/// Returns `true` when `candidate_bytes` is byte-identical (or, for `.json`
/// slots, merges to an identical JSON value) to the shipped system default.
///
/// Used to enforce zero-bloat sparse storage: saving or importing an unmodified
/// system default skips insertion and auto-deletes any pre-existing override.
pub fn is_equivalent_to_system_default(
  base_files: &BTreeMap<String, Vec<u8>>,
  slot_path: &str,
  candidate_bytes: &[u8],
) -> bool {
  let Some(base_bytes) = base_files.get(slot_path) else {
    return false;
  };
  if candidate_bytes == base_bytes.as_slice() {
    return true;
  }
  if slot_path.ends_with(".json") {
    let Ok(base_val) = serde_json::from_slice::<Value>(base_bytes) else {
      return false;
    };
    let Ok(merged) = merge_sparse_json_object(base_bytes, candidate_bytes, slot_path) else {
      return false;
    };
    let Ok(merged_val) = serde_json::from_slice::<Value>(&merged) else {
      return false;
    };
    return merged_val == base_val;
  }
  false
}

/// Build a byte-deterministic `.zip` archive containing ONLY editable slots for
/// `scope` (never locked HTML OAuth/JS files or binary Mail inline assets).
pub fn build_template_slots_export_zip(
  scope: TemplateSlotScope,
  variant: TemplateSlotExportVariant,
  files: &BTreeMap<String, Vec<u8>>,
) -> Result<ExportedTemplateSlotsZip, String> {
  let slots = allowed_override_slots(scope);
  let mut buffer = Vec::new();
  {
    let mut writer = ZipWriter::new(Cursor::new(&mut buffer));
    let options = SimpleFileOptions::default()
      .compression_method(CompressionMethod::Deflated)
      .last_modified_time(DateTime::default())
      .unix_permissions(0o644);

    for slot_path in &slots {
      let bytes = files
        .get(slot_path)
        .ok_or_else(|| format!("missing {scope} slot `{slot_path}` in export catalog"))?;
      writer
        .start_file(slot_path, options)
        .and_then(|_| writer.write_all(bytes).map_err(Into::into))
        .map_err(|e| format!("write `{slot_path}` to slot export zip: {e}"))?;
    }
    writer.finish().map_err(|e| format!("finalize slot export zip: {e}"))?;
  }

  let sha256 = hex::encode(Sha256::digest(&buffer));
  let filename = format!("myoxus-{}-templates-{}.zip", scope.as_str(), variant.as_str());
  Ok(ExportedTemplateSlotsZip {
    filename,
    bytes: buffer,
    sha256,
    file_count: slots.len(),
  })
}

/// Fail-closed parser for a sparse `.zip` import targeting `scope`.
///
/// Rejects oversized archives, zip bombs, symlinks, encrypted entries,
/// duplicate paths, directory traversal, unknown or system-locked paths, empty
/// archives, NUL bytes, and invalid UTF-8 before any compilation or DB write.
pub fn parse_template_slots_import_zip(
  scope: TemplateSlotScope,
  zip_bytes: &[u8],
) -> Result<BTreeMap<String, Vec<u8>>, String> {
  if zip_bytes.is_empty() {
    return Err("slot override ZIP archive is empty".into());
  }
  if zip_bytes.len() > MAX_SLOT_IMPORT_ZIP_BYTES {
    return Err(format!(
      "slot override ZIP archive exceeds {MAX_SLOT_IMPORT_ZIP_BYTES} byte limit"
    ));
  }

  let allowed_slots = allowed_override_slots(scope);
  let max_entries = allowed_slots.len() * 2 + 32;
  let mut archive = ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| format!("invalid ZIP archive: {e}"))?;
  if archive
    .has_overlapping_entries()
    .map_err(|e| format!("invalid ZIP central directory: {e}"))?
  {
    return Err("slot override ZIP archive contains overlapping entries".into());
  }
  // `zip` stores parsed central-directory records in a filename-keyed map, so
  // byte-identical duplicate filenames silently reduce `archive.len()` below
  // the EOCD total-entry count. Fail closed when any entry was shadowed.
  if let Some(eocd_entries) = eocd_total_entries(zip_bytes)
    && eocd_entries != archive.len()
  {
    return Err(format!(
      "slot override ZIP archive contains duplicate or shadowed entries ({eocd_entries} central-directory entries vs {} unique)",
      archive.len()
    ));
  }
  if archive.len() > max_entries {
    return Err(format!(
      "slot override ZIP archive contains too many entries ({} > {max_entries})",
      archive.len()
    ));
  }

  let mut entries = BTreeMap::new();
  let mut seen = BTreeSet::new();
  let mut total_uncompressed: usize = 0;

  for idx in 0..archive.len() {
    let entry = archive
      .by_index(idx)
      .map_err(|e| format!("cannot read ZIP entry #{idx}: {e}"))?;
    if entry.is_symlink() {
      return Err(format!("ZIP entry #{idx} is a symlink and is not permitted"));
    }
    if entry.encrypted() {
      return Err(format!("ZIP entry #{idx} is encrypted and is not permitted"));
    }
    let raw_name = entry
      .name()
      .map_err(|e| format!("ZIP entry #{idx} has invalid filename: {e}"))?
      .into_owned();
    if entry.is_dir() {
      if entry
        .unix_mode()
        .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o040000))
      {
        return Err(format!(
          "ZIP directory entry `{raw_name}` has unsupported Unix file mode"
        ));
      }
      if raw_name.contains('\\') {
        return Err(format!("ZIP directory entry `{raw_name}` uses invalid path separators"));
      }
      let dir = raw_name.strip_suffix('/').unwrap_or(&raw_name);
      let prefix = format!("{dir}/");
      if !is_canonical_slot_path(dir) || !allowed_slots.iter().any(|slot| slot.starts_with(&prefix)) {
        return Err(format!(
          "ZIP directory entry `{raw_name}` is not an editable {scope} template directory"
        ));
      }
      continue;
    }
    if entry
      .unix_mode()
      .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000))
    {
      return Err(format!(
        "ZIP entry `{raw_name}` is not a regular file and is not permitted"
      ));
    }
    if !is_allowed_override_slot(scope, &raw_name) {
      return Err(format!(
        "ZIP entry `{raw_name}` is not an editable {scope} template slot"
      ));
    }
    if !seen.insert(raw_name.to_ascii_lowercase()) {
      return Err(format!("ZIP archive contains duplicate slot entry `{raw_name}`"));
    }
    let declared_size = entry.size();
    if declared_size > MAX_TEMPLATE_SLOT_OVERRIDE_BYTES as u64 {
      return Err(format!(
        "ZIP entry `{raw_name}` exceeds {MAX_TEMPLATE_SLOT_OVERRIDE_BYTES} byte limit"
      ));
    }

    let mut content = Vec::new();
    let max_read = (MAX_TEMPLATE_SLOT_OVERRIDE_BYTES as u64) + 1;
    entry
      .take(max_read)
      .read_to_end(&mut content)
      .map_err(|e| format!("read ZIP entry `{raw_name}`: {e}"))?;
    if content.len() > MAX_TEMPLATE_SLOT_OVERRIDE_BYTES {
      return Err(format!(
        "ZIP entry `{raw_name}` exceeds {MAX_TEMPLATE_SLOT_OVERRIDE_BYTES} byte limit"
      ));
    }
    if content.len() as u64 != declared_size {
      return Err(format!(
        "ZIP entry `{raw_name}` uncompressed size ({}) does not match header size ({declared_size})",
        content.len()
      ));
    }
    total_uncompressed = total_uncompressed.saturating_add(content.len());
    if total_uncompressed > MAX_SLOT_IMPORT_ZIP_BYTES {
      return Err(format!(
        "uncompressed ZIP payload exceeds {MAX_SLOT_IMPORT_ZIP_BYTES} byte limit"
      ));
    }
    validate_slot_override_bytes(scope, &raw_name, &content)?;
    entries.insert(raw_name, content);
  }

  if entries.is_empty() {
    return Err(format!(
      "slot override ZIP archive contains no editable {scope} template files"
    ));
  }
  Ok(entries)
}

/// Read the standard 32-bit ZIP End-of-Central-Directory total entry count so
/// duplicate filenames silently shadowed by `zip::ZipArchive`'s filename map
/// are detected and rejected fail-closed.
fn eocd_total_entries(zip_bytes: &[u8]) -> Option<usize> {
  if zip_bytes.len() < 22 {
    return None;
  }
  let min_start = zip_bytes.len().saturating_sub(22 + 65_535);
  for pos in (min_start..=zip_bytes.len() - 22).rev() {
    if &zip_bytes[pos..pos + 4] == b"PK\x05\x06" {
      let comment_len = u16::from_le_bytes([zip_bytes[pos + 20], zip_bytes[pos + 21]]) as usize;
      if pos + 22 + comment_len == zip_bytes.len() {
        let total = u16::from_le_bytes([zip_bytes[pos + 10], zip_bytes[pos + 11]]);
        return (total != u16::MAX).then_some(total as usize);
      }
    }
  }
  None
}

/// Render a realistic sample HTML/SVG preview for one editable standard-page
/// slot (`HTML_STANDARD_EDITABLE_SLOTS` only — never `mcp_oauth`).
pub fn render_html_sample_for_slot(
  renderer: &HtmlRenderer,
  slot_path: &str,
  locale_override: Option<&str>,
) -> Result<(String, &'static str), String> {
  if !HTML_STANDARD_EDITABLE_SLOTS.contains(&slot_path) {
    return Err(format!(
      "HTML slot `{slot_path}` is system-locked or unknown and cannot be previewed here"
    ));
  }

  let locale = match slot_path
    .strip_prefix("i18n/")
    .and_then(|rest| rest.strip_suffix(".json"))
  {
    Some(lang) => lang,
    None => match locale_override
      .map(str::trim)
      .and_then(|l| l.split(['-', '_']).next())
      .map(str::to_ascii_lowercase)
      .as_deref()
    {
      Some("de") => "de",
      Some("fr") => "fr",
      Some("es") => "es",
      _ => "en",
    },
  };

  let sample_ir = || PublicDocIr {
    native_fields: Vec::new(),
    document: Document {
      workspace_id: Uuid::nil(),
      doc_id: Uuid::nil(),
      title: "Q4 Architecture & Delivery Guide".into(),
      public_mode: "Page".into(),
      metadata_badges: vec![
        DocumentBadge {
          key: "status".into(),
          label: "Status".into(),
          value: "Published".into(),
        },
        DocumentBadge {
          key: "version".into(),
          label: "Version".into(),
          value: "1.0".into(),
        },
      ],
      blocks: vec![
        Block::Heading {
          block_id: "h-overview".into(),
          level: 2,
          text: vec![InlineText::plain("Overview")],
        },
        Block::Paragraph {
          block_id: "p-intro".into(),
          text: vec![InlineText::plain(
            "This live preview renders your effective HTML template and stylesheet with representative workspace data.",
          )],
        },
        Block::List {
          block_id: "l-highlights".into(),
          list: PublicList {
            kind: PublicListKind::Bulleted,
            items: vec![
              PublicListItem {
                block_id: "li-1".into(),
                todo_checked: None,
                text: vec![InlineText::plain("Immutable system feature bundles")],
                children: vec![],
              },
              PublicListItem {
                block_id: "li-2".into(),
                todo_checked: None,
                text: vec![InlineText::plain("Sparse operator overrides with instant hot-reload")],
                children: vec![],
              },
            ],
          },
        },
      ],
      assets: vec![],
    },
    diagnostics: vec![],
    native_children: Default::default(),
    native_tables: Default::default(),
    mutation_partial: false,
    native_citations: Default::default(),
    native_text: Default::default(),
  };

  let sample_options = || HtmlRenderOptions {
    canonical_url: "https://myoxus.example/public/preview/q4-architecture".into(),
    // Sandboxed `srcDoc` iframes have an opaque origin where relative URLs
    // fail to fetch; use zero-network data URIs so live previews stay clean.
    theme_css_url: "data:text/css;charset=utf-8,".into(),
    favicon_url: "data:,".into(),
    noindex: true,
    locale: locale.to_owned(),
    snapshot_relative_links: false,
    site_shell: PublicSiteShellOptions {
      breadcrumbs_enabled: true,
      toc_enabled: true,
      breadcrumbs: vec![
        PublicBreadcrumb {
          label: "Product Engineering".into(),
          href: Some("/public/preview".into()),
        },
        PublicBreadcrumb {
          label: "Q4 Architecture & Delivery Guide".into(),
          href: None,
        },
      ],
      ..Default::default()
    },
  };

  match slot_path {
    "public_page.html.tera"
    | "assets/public.css"
    | "i18n/en.json"
    | "i18n/de.json"
    | "i18n/fr.json"
    | "i18n/es.json" => {
      let out = render_document_html(renderer, &sample_ir(), &sample_options())?;
      // Sandboxed `<iframe sandbox="" srcDoc>` blocks scripts and logs a browser
      // console error when inline `public.js` is present. Strip it for passive
      // Admin previews only while keeping live `render_document_html` untouched.
      let inline_script = format!("<script defer>{}</script>", renderer.public_js());
      let html = out.html.replace(&inline_script, "");
      Ok((html, "text/html; charset=utf-8"))
    }
    "workspace_page.html.tera" => {
      let html = render_workspace_page(
        renderer,
        &WorkspacePageContext {
          title: Some("Product Engineering"),
          summary: Some("Public engineering handbook, architecture decisions, and release notes."),
          avatar: None,
          indexable: true,
        },
      )?;
      Ok((html, "text/html; charset=utf-8"))
    }
    "private_page.html.tera" => {
      let out = render_private_document_html(
        renderer,
        &sample_ir(),
        &PrivateHtmlRenderOptions {
          theme_css_url: "data:text/css;charset=utf-8,".into(),
          locale: locale.to_owned(),
          portable_css: Some(
            ":root { color-scheme: light dark; font-family: system-ui, -apple-system, sans-serif; }".into(),
          ),
        },
      )?;
      Ok((out.html, "text/html; charset=utf-8"))
    }
    "rsvp_page.html.tera" => {
      let html = render_rsvp_page(
        renderer,
        &RsvpPageContext {
          state: RsvpPageState::Success,
          status: Some("accepted"),
          event_title: Some("Weekly Engineering Sync"),
          failure: None,
        },
      )?;
      // Sandboxed `srcDoc` iframes have an opaque origin where relative stylesheet URLs fail to fetch.
      let html = html
        .replace(
          r#"href="/api/branding/theme.css""#,
          r#"href="data:text/css;charset=utf-8,""#,
        )
        .replace("href='/api/branding/theme.css'", "href='data:text/css;charset=utf-8,'");
      Ok((html, "text/html; charset=utf-8"))
    }
    "social_card.svg.tera" => {
      let svg = render_social_card_svg(
        renderer,
        &SocialCardInput {
          title: "Q4 Architecture & Delivery Guide",
          subtitle: "Product Engineering · Public Knowledge Base",
          brand: "Myoxus",
          theme: SocialCardTheme::default(),
        },
      )?;
      Ok((svg, "image/svg+xml"))
    }
    other => Err(format!(
      "HTML slot `{other}` is not previewable via standard HTML slot preview"
    )),
  }
}

/// Rewrite MIME `cid:<asset.id>` references to self-contained `data:` URIs
/// strictly for sandboxed `<iframe sandbox="" srcDoc={...} />` live previews
/// (preventing `ERR_UNKNOWN_URL_SCHEME` console errors while keeping production
/// SMTP MIME attachments untouched).
pub(crate) fn inline_mail_preview_assets(mut html: String, assets: &[crate::mail::InlineMailAsset]) -> String {
  // Replace longest `cid:` identifiers first so prefix-sharing IDs such as
  // `myoxus-inter-latin` never clobber `myoxus-inter-latin-ext`.
  let mut ordered: Vec<&crate::mail::InlineMailAsset> = assets.iter().collect();
  ordered.sort_by_key(|asset| std::cmp::Reverse(asset.id.len()));
  for asset in ordered {
    let cid = format!("cid:{}", asset.id);
    if html.contains(&cid) {
      let data_uri = format!("data:{};base64,{}", asset.content_type, B64.encode(&asset.bytes));
      html = html.replace(&cid, &data_uri);
    }
  }
  html
}

/// Helper filtering currently active overrides from `db_rows` (excluding slots
/// currently marked `Incompatible` so fixing or editing an unrelated slot is
/// not blocked by a stale post-upgrade row).
pub(crate) fn active_override_bytes_map(
  diagnostics: &[TemplateSlotDiagnostic],
  db_rows: &[myoxus_domain::template_slot_override::TemplateSlotOverride],
) -> BTreeMap<String, Vec<u8>> {
  let incompatible: BTreeSet<&str> = diagnostics
    .iter()
    .filter(|d| d.status == TemplateSlotStatus::Incompatible)
    .map(|d| d.slot_path.as_str())
    .collect();
  db_rows
    .iter()
    .filter(|row| !incompatible.contains(row.slot_path.as_str()))
    .map(|row| (row.slot_path.clone(), row.content_bytes.clone()))
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::path::Path;

  fn build_raw_zip(entries: &[(&str, Option<u32>, &[u8])]) -> Vec<u8> {
    let mut buf = Vec::new();
    {
      let mut writer = ZipWriter::new(Cursor::new(&mut buf));
      for &(name, unix_mode, body) in entries {
        let mut opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        if let Some(mode) = unix_mode {
          opts = opts.unix_permissions(mode);
        }
        if unix_mode.is_some_and(|mode| (mode & 0o170000) == 0o120000) {
          writer.add_symlink(name, "/etc/passwd", opts).expect("add symlink");
        } else if name.ends_with('/') {
          writer.add_directory(name, opts).expect("add dir");
        } else {
          writer.start_file(name, opts).expect("start file");
          writer.write_all(body).expect("write body");
        }
      }
      writer.finish().expect("finish zip");
    }
    buf
  }

  #[test]
  fn zip_import_parser_accepts_valid_dirs_and_rejects_symlinks_traversal_locked_dirs_and_non_regular_files() {
    // Valid `zip -r` style directory entry (`de/`) + regular file passes cleanly.
    let valid_zip = build_raw_zip(&[
      ("de/", Some(0o040755), b""),
      ("de/welcome.html", Some(0o100644), b"<p>Hi</p>"),
    ]);
    let parsed = parse_template_slots_import_zip(TemplateSlotScope::Mail, &valid_zip).expect("valid zip");
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed["de/welcome.html"], b"<p>Hi</p>");

    // Trailing-slash symlink directory entry fails closed.
    let dir_symlink = build_raw_zip(&[
      ("de/", Some(0o120777), b""),
      ("de/welcome.html", Some(0o100644), b"<p>Hi</p>"),
    ]);
    assert!(parse_template_slots_import_zip(TemplateSlotScope::Mail, &dir_symlink).is_err());

    // Traversal directory entry fails closed.
    let traversal_dir = build_raw_zip(&[
      ("../escape/", Some(0o040755), b""),
      ("de/welcome.html", Some(0o100644), b"<p>Hi</p>"),
    ]);
    assert!(parse_template_slots_import_zip(TemplateSlotScope::Mail, &traversal_dir).is_err());

    // System-locked HTML directory (`i18n/mcp_oauth/`) fails closed even if empty.
    let locked_dir = build_raw_zip(&[
      ("i18n/mcp_oauth/", Some(0o040755), b""),
      ("assets/public.css", Some(0o100644), b"body{}"),
    ]);
    assert!(parse_template_slots_import_zip(TemplateSlotScope::Html, &locked_dir).is_err());

    // Non-regular Unix FIFO entry fails closed (patch central-directory Unix
    // mode bits to `S_IFIFO` since `ZipWriter::start_file` forces `S_IFREG`).
    let mut fifo_entry = build_raw_zip(&[("assets/public.css", Some(0o100644), b"body{}")]);
    let cd_pos = fifo_entry
      .windows(4)
      .position(|w| w == b"PK\x01\x02")
      .expect("central directory header");
    fifo_entry[cd_pos + 40..cd_pos + 42].copy_from_slice(&(0o010644u16).to_le_bytes());
    assert!(parse_template_slots_import_zip(TemplateSlotScope::Html, &fifo_entry).is_err());

    // Duplicate slot entry fails closed (craft two same-length filenames then
    // patch the second name to collide so `ZipWriter` admits the fixture).
    let mut dup_entry = build_raw_zip(&[
      ("assets/public.css", Some(0o100644), b"body{}"),
      ("assets/public.c2s", Some(0o100644), b"body{margin:0}"),
    ]);
    let needle = b"assets/public.c2s";
    let replacement = b"assets/public.css";
    while let Some(pos) = dup_entry.windows(needle.len()).position(|w| w == needle) {
      dup_entry[pos..pos + needle.len()].copy_from_slice(replacement);
    }
    assert!(parse_template_slots_import_zip(TemplateSlotScope::Html, &dup_entry).is_err());
  }

  #[test]
  fn html_sample_preview_normalizes_bcp47_locales() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
    let bundle = crate::feature_bundles::capture_feature_source(&root, "features/html-templates/manifest.yaml")
      .expect("capture html bundle");
    let renderer = HtmlRenderer::from_files(bundle.html_catalogs["html.catalog"].files.clone()).expect("html renderer");
    let (html, content_type) =
      render_html_sample_for_slot(&renderer, "public_page.html.tera", Some("de-DE")).expect("render de-DE");
    assert_eq!(content_type, "text/html; charset=utf-8");
    assert!(
      html.contains(r#"lang="de""#),
      "expected normalized German lang attribute"
    );
    assert!(
      !html.contains("<script"),
      "passive sandboxed public_page preview must not emit <script> tags"
    );
    let (rsvp_html, rsvp_ct) =
      render_html_sample_for_slot(&renderer, "rsvp_page.html.tera", Some("en")).expect("render rsvp");
    assert_eq!(rsvp_ct, "text/html; charset=utf-8");
    assert!(
      !rsvp_html.contains(r#"href="/api/branding/theme.css""#),
      "sandboxed RSVP preview must not emit relative theme stylesheet fetches"
    );
  }

  #[test]
  fn inline_mail_preview_assets_replaces_prefix_sharing_cids_without_clobbering() {
    let assets = vec![
      crate::mail::InlineMailAsset {
        id: "myoxus-inter-latin",
        content_type: "font/woff2",
        bytes: b"LATIN".to_vec(),
      },
      crate::mail::InlineMailAsset {
        id: "myoxus-inter-latin-ext",
        content_type: "font/woff2",
        bytes: b"LATIN_EXT".to_vec(),
      },
    ];
    let html = r#"src: url("cid:myoxus-inter-latin-ext"), url("cid:myoxus-inter-latin");"#.to_owned();
    let inlined = inline_mail_preview_assets(html, &assets);
    assert!(!inlined.contains("cid:"));
    assert!(!inlined.contains("-ext\""));
    assert!(inlined.contains(&format!("data:font/woff2;base64,{}", B64.encode(b"LATIN"))));
    assert!(inlined.contains(&format!("data:font/woff2;base64,{}", B64.encode(b"LATIN_EXT"))));
  }
}
