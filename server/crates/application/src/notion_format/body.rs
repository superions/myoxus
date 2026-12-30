// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure Notion Page-body extraction and Virgultum Yjs projection.
//!
//! Converts Notion HTML fragments (and Markdown+CSV row bodies) directly into
//! canonical Virgultum Yjs blocks through [`YjsDocumentBuilder`] and
//! [`yjs::markdown`]. Carries zero `database` imports and zero raw asset byte
//! buffers in RAM: callers supply metadata-only `asset_sizes` plus a narrow
//! [`NotionUriResolver`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use scraper::{ElementRef, Html, Selector};
use yjs::{
  MarkdownDocumentReference, MarkdownLinkResolution, MarkdownLinkTarget, MarkdownResolvedAttachment,
  YjsDocumentBuilder, YjsTextSegment,
};
use yrs::types::{Attrs, text::YChange};
use yrs::{Any, Map, ReadTxn, StateVector, Text, Transact, Update, updates::decoder::Decode};

use super::parser::{derive_page_id_from_path, is_notion_page_path};
use super::{
  NotionDiagnostic, NotionDiagnosticCode, NotionDiagnosticSeverity, NotionPageBody, is_reserved_snapshot_uri,
  is_safe_external_href, is_safe_link_href,
};

const MAX_HTML_NESTING_DEPTH: usize = 100;
const MAX_TABLE_ROWS: usize = 1_000;
const MAX_TABLE_COLS: usize = 100;
const MAX_TABLE_CELLS: usize = 100_000;

static TITLE_SELECTOR: LazyLock<Selector> = LazyLock::new(|| Selector::parse("title").expect("static selector"));
static DATABASE_SELECTOR: LazyLock<Selector> =
  LazyLock::new(|| Selector::parse("table.collection-content").expect("static selector"));
static CHROME_REMOVE_SELECTOR: LazyLock<Selector> = LazyLock::new(|| {
  Selector::parse(
    "script, style, table.collection-content, .page-properties, .properties, .collection-header, .page-header-icon, .page-cover, h1.page-title",
  )
  .expect("static selector")
});
static BODY_SELECTOR: LazyLock<Selector> = LazyLock::new(|| Selector::parse("body").expect("static selector"));
static CODE_SELECTOR: LazyLock<Selector> = LazyLock::new(|| Selector::parse("code").expect("static selector"));
static CHECKBOX_INPUT_SELECTOR: LazyLock<Selector> =
  LazyLock::new(|| Selector::parse("input[type=checkbox]").expect("static selector"));
static IMG_SELECTOR: LazyLock<Selector> = LazyLock::new(|| Selector::parse("img").expect("static selector"));
static FIGCAPTION_SELECTOR: LazyLock<Selector> =
  LazyLock::new(|| Selector::parse("figcaption").expect("static selector"));
static LINK_SELECTOR: LazyLock<Selector> = LazyLock::new(|| Selector::parse("a[href]").expect("static selector"));
static ANNOTATION_SELECTOR: LazyLock<Selector> =
  LazyLock::new(|| Selector::parse("annotation").expect("static selector"));
static KATEX_HTML_SELECTOR: LazyLock<Selector> =
  LazyLock::new(|| Selector::parse(".katex-html").expect("static selector"));
static KATEX_MATHML_SELECTOR: LazyLock<Selector> =
  LazyLock::new(|| Selector::parse(".katex-mathml").expect("static selector"));
static ICON_SELECTOR: LazyLock<Selector> = LazyLock::new(|| Selector::parse(".icon").expect("static selector"));

/// Narrow URI projection boundary injected by callers so `notion_format`
/// stays independent of `database::import_export` and `workspace_import` URI
/// conventions.
pub trait NotionUriResolver {
  /// Format the target URI for a matched internal Notion document key.
  fn document_uri(&self, document_key: &str) -> String;
  /// Format the `sourceId` URI for a matched archive asset path.
  fn asset_uri(&self, asset_key: &str) -> String;
}

/// Output of converting one Notion Page body into canonical Virgultum Yjs.
#[derive(Debug)]
pub struct PageBodyConversion {
  pub update: Vec<u8>,
  pub block_count: usize,
  pub rewritten_internal_links: usize,
  pub asset_keys: Vec<String>,
  pub diagnostics: Vec<NotionDiagnostic>,
}

/// Metadata-only context required for body conversion (zero `Vec<u8>` bytes in RAM).
pub struct PageBodyContext<'a> {
  pub document_keys_by_page_id: &'a BTreeMap<String, String>,
  pub asset_sizes: &'a BTreeMap<String, u64>,
  pub uri_resolver: &'a dyn NotionUriResolver,
}

pub fn extract_page_title(html: &str) -> Option<String> {
  let document = Html::parse_document(html);
  document
    .select(&TITLE_SELECTOR)
    .next()
    .map(|title| title.text().collect::<String>().trim().to_string())
    .filter(|title| !title.is_empty())
}

/// Extract both `<title>` and sanitized Page body fragment in a single DOM parse.
pub fn extract_page_title_and_body(entry_path: &str, html: &str) -> (Option<String>, NotionPageBody) {
  extract_page_title_and_body_with_options(entry_path, html, true)
}

/// Extract `<title>` and sanitized Page body fragment, optionally suppressing
/// inline-database placeholder markers when the caller embeds native
/// reference-only `myoxus:database` blocks for tables hosted on this page.
pub fn extract_page_title_and_body_with_options(
  entry_path: &str,
  html: &str,
  emit_inline_database_placeholders: bool,
) -> (Option<String>, NotionPageBody) {
  let mut document = Html::parse_document(html);
  let title = document
    .select(&TITLE_SELECTOR)
    .next()
    .map(|title| title.text().collect::<String>().trim().to_string())
    .filter(|title| !title.is_empty());
  let inline_database_count = if emit_inline_database_placeholders {
    document.select(&DATABASE_SELECTOR).count()
  } else {
    0
  };
  let node_ids = document
    .select(&CHROME_REMOVE_SELECTOR)
    .map(|element| element.id())
    .collect::<Vec<_>>();
  for node_id in node_ids {
    if let Some(mut node) = document.tree.get_mut(node_id) {
      node.detach();
    }
  }
  let mut html_fragment = document
    .select(&BODY_SELECTOR)
    .next()
    .map(|body| body.inner_html())
    .unwrap_or_default();
  for _ in 0..inline_database_count {
    html_fragment.push_str("<div data-myoxus-notion-unsupported=\"inline-database\">Inline Database omitted</div>");
  }
  (title, NotionPageBody::html(entry_path, html_fragment))
}

/// Strip executable nodes and Notion page/database chrome, returning only the
/// editable Page subtree.
pub fn extract_page_body(entry_path: &str, html: &str) -> NotionPageBody {
  extract_page_title_and_body(entry_path, html).1
}

/// Convert a bounded Notion Page body (HTML fragment or Markdown source) into
/// canonical Virgultum Yjs blocks.
pub fn convert_page_body(title: &str, body: &NotionPageBody, context: PageBodyContext<'_>) -> PageBodyConversion {
  convert_page_body_with_database_embeds(title, body, context, &[])
}

/// Convert a bounded Notion Page body into canonical Virgultum Yjs blocks and
/// append native reference-only `myoxus:database` embeds `(database_id, view_id)`
/// for databases hosted on this page.
pub fn convert_page_body_with_database_embeds(
  title: &str,
  body: &NotionPageBody,
  context: PageBodyContext<'_>,
  database_embeds: &[(String, Option<String>)],
) -> PageBodyConversion {
  if let Some(markdown) = body.markdown.as_deref() {
    let mut converted = convert_markdown_page_body(title, &body.entry_path, markdown, context);
    if !database_embeds.is_empty() {
      let appended = append_database_references_to_yjs(&mut converted.update, database_embeds);
      converted.block_count = converted.block_count.saturating_add(appended);
    }
    return converted;
  }

  let fragment = Html::parse_fragment(&body.html_fragment);
  let mut state = ConversionState {
    builder: YjsDocumentBuilder::new(title),
    context,
    entry_path: body.entry_path.clone(),
    rewritten_internal_links: 0,
    asset_keys: BTreeSet::new(),
    diagnostics: Vec::new(),
    callout_depth: 0,
    hoisted_after_callout: Vec::new(),
  };
  let root = fragment.root_element();
  emit_container(root, &mut state, 0);
  drain_hoisted_blocks(&mut state, 0);
  for (database_id, view_id) in database_embeds {
    state
      .builder
      .push_database_reference_under(database_id, view_id.as_deref(), None);
  }
  let block_count = state.builder.block_count();
  PageBodyConversion {
    update: state.builder.encode(),
    block_count,
    rewritten_internal_links: state.rewritten_internal_links,
    asset_keys: state.asset_keys.into_iter().collect(),
    diagnostics: state.diagnostics,
  }
}

fn append_database_references_to_yjs(update: &mut Vec<u8>, database_embeds: &[(String, Option<String>)]) -> usize {
  let doc = yrs::Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  let Ok(parsed) = Update::decode_v1(update) else {
    return 0;
  };
  {
    let mut txn = doc.transact_mut();
    if txn.apply_update(parsed).is_err() {
      return 0;
    }
  }
  let mut txn = doc.transact_mut();
  let note_children = blocks.iter(&txn).find_map(|(_, value)| {
    let yrs::Out::YMap(block) = value else {
      return None;
    };
    let is_note = matches!(
      block.get(&txn, "sys:flavour"),
      Some(yrs::Out::Any(Any::String(flavour))) if yjs::resolve_flavour(flavour.as_ref()) == "myoxus:note"
    );
    if !is_note {
      return None;
    }
    match block.get(&txn, "sys:children") {
      Some(yrs::Out::YArray(children)) => Some(children),
      _ => None,
    }
  });
  let Some(note_children) = note_children else {
    return 0;
  };
  let mut added = 0usize;
  for (database_id, view_id) in database_embeds {
    let trimmed_db = database_id.trim();
    if trimmed_db.is_empty() {
      continue;
    }
    let block_id = format!("notion-db-ref-{}", uuid::Uuid::new_v4().simple());
    let block = blocks.insert(&mut txn, block_id.as_str(), yrs::MapPrelim::default());
    block.insert(&mut txn, "sys:id", block_id.as_str());
    block.insert(&mut txn, "sys:flavour", "myoxus:database");
    block.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    block.insert(&mut txn, "prop:serverDatabaseId", trimmed_db);
    if let Some(view) = view_id.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
      block.insert(&mut txn, "prop:serverViewId", view);
    }
    use yrs::Array;
    note_children.push_back(&mut txn, block_id.as_str());
    added += 1;
  }
  drop(txn);
  if added > 0 {
    *update = doc.transact().encode_state_as_update_v1(&StateVector::default());
  }
  added
}

fn convert_markdown_page_body(
  title: &str,
  entry_path: &str,
  markdown: &str,
  context: PageBodyContext<'_>,
) -> PageBodyConversion {
  let mut diagnostics = Vec::new();
  let mut asset_keys = BTreeSet::new();
  let mut image_replacements = HashMap::new();
  let mut resolved_asset_uris = HashSet::new();
  let mut resolved_document_uris = HashSet::new();

  for source in crate::markdown::markdown_image_sources(markdown) {
    if let Some(asset_key) = resolve_asset_key(entry_path, &source, context.asset_sizes) {
      let uri = context.uri_resolver.asset_uri(&asset_key);
      asset_keys.insert(asset_key);
      resolved_asset_uris.insert(uri.clone());
      image_replacements.insert(source, uri);
    }
  }

  let rewritten_markdown = if image_replacements.is_empty() {
    markdown.to_string()
  } else {
    crate::markdown::rewrite_markdown_image_sources(markdown, &image_replacements)
      .unwrap_or_else(|_| markdown.to_string())
  };

  let rewritten_links = std::cell::Cell::new(0usize);
  let md_doc_uris = std::cell::RefCell::new(HashSet::<String>::new());
  let md_asset_uris = std::cell::RefCell::new(HashSet::<String>::new());
  let md_assets = std::cell::RefCell::new(BTreeSet::<String>::new());

  // Matched internal Notion page links become native references immediately;
  // disallowed schemes, unresolved internal Notion links, inline asset links,
  // and missing/unsafe images are sanitized cleanly on the resulting Yjs blocks
  // so `yjs::markdown` never persists disallowed URIs while literal code blocks
  // stay byte-for-byte untouched.
  let imported = yjs::markdown_to_yjs_with_link_and_attachment_resolver(
    title,
    &rewritten_markdown,
    &|target| match target {
      MarkdownLinkTarget::Url(url) => {
        if !is_safe_link_href(url) || is_safe_external_href(url) || url.trim().starts_with('#') {
          return MarkdownLinkResolution::Ordinary;
        }
        if let Some(path) = decoded_path(url)
          && (is_notion_page_path(&path) || path.to_ascii_lowercase().ends_with(".csv"))
        {
          let page_id = derive_page_id_from_path(&path);
          if let Some(document_key) = context.document_keys_by_page_id.get(&page_id) {
            let uri = context.uri_resolver.document_uri(document_key);
            rewritten_links.set(rewritten_links.get() + 1);
            md_doc_uris.borrow_mut().insert(uri.clone());
            return MarkdownLinkResolution::Reference(MarkdownDocumentReference {
              page_id: uri,
              ..Default::default()
            });
          }
        }
        MarkdownLinkResolution::Ordinary
      }
      MarkdownLinkTarget::Wiki(_) => MarkdownLinkResolution::Unresolved,
    },
    &|url, _label| {
      let asset_key = resolve_asset_key(entry_path, url, context.asset_sizes)?;
      let uri = context.uri_resolver.asset_uri(&asset_key);
      md_assets.borrow_mut().insert(asset_key.clone());
      md_asset_uris.borrow_mut().insert(uri.clone());
      let size = context
        .asset_sizes
        .get(&asset_key)
        .copied()
        .unwrap_or(0)
        .min(i64::MAX as u64) as i64;
      let mime = mime_guess::from_path(&asset_key).first_or_octet_stream().to_string();
      let raw_name = asset_key.rsplit('/').next().unwrap_or("attachment");
      let safe_name = sanitize_untrusted_text_prop(raw_name);
      let name = if safe_name.is_empty() {
        "attachment".to_string()
      } else {
        safe_name
      };
      Some(MarkdownResolvedAttachment {
        source_id: uri,
        name,
        mime,
        size,
      })
    },
  );

  resolved_document_uris.extend(md_doc_uris.into_inner());
  resolved_asset_uris.extend(md_asset_uris.into_inner());
  asset_keys.extend(md_assets.into_inner());

  match imported {
    Ok(result) => {
      let (sanitized_update, block_count) = sanitize_markdown_yjs_blocks(
        &result.yjs_binary,
        entry_path,
        &context,
        &resolved_document_uris,
        &mut resolved_asset_uris,
        &mut asset_keys,
        &mut diagnostics,
      );
      PageBodyConversion {
        update: sanitized_update,
        block_count,
        rewritten_internal_links: rewritten_links.get(),
        asset_keys: asset_keys.into_iter().collect(),
        diagnostics,
      }
    }
    Err(error) => {
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::PageBodyUnsupported,
        NotionDiagnosticSeverity::Warning,
        format!("$.pageBody[{entry_path}]"),
        format!("Notion Markdown page body fell back to plain text: {error}"),
      ));
      let mut builder = YjsDocumentBuilder::new(title);
      if !markdown.trim().is_empty() {
        builder.push_paragraph(&[YjsTextSegment::plain(markdown)]);
      }
      let block_count = builder.block_count();
      // Fallback emits only plain text; never report phantom links or assets.
      PageBodyConversion {
        update: builder.encode(),
        block_count,
        rewritten_internal_links: 0,
        asset_keys: Vec::new(),
        diagnostics,
      }
    }
  }
}

/// Sanitize the Yjs update emitted by `yjs::markdown` so disallowed URL schemes,
/// forged reserved snapshot URIs, unresolved internal Notion links, and missing
/// or unsafe image sources never survive into persisted Yjs blocks, while
/// inline links to archive assets are rewritten and tracked in `asset_keys`.
fn sanitize_markdown_yjs_blocks(
  update: &[u8],
  entry_path: &str,
  context: &PageBodyContext<'_>,
  resolved_document_uris: &HashSet<String>,
  resolved_asset_uris: &mut HashSet<String>,
  asset_keys: &mut BTreeSet<String>,
  diagnostics: &mut Vec<NotionDiagnostic>,
) -> (Vec<u8>, usize) {
  let doc = yrs::Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  let Ok(parsed) = Update::decode_v1(update) else {
    return (update.to_vec(), 0);
  };
  {
    let mut txn = doc.transact_mut();
    if txn.apply_update(parsed).is_err() {
      return (update.to_vec(), 0);
    }
  }

  let mut txn = doc.transact_mut();
  let block_maps = blocks
    .iter(&txn)
    .filter_map(|(_, value)| match value {
      yrs::Out::YMap(block) => Some(block),
      _ => None,
    })
    .collect::<Vec<_>>();

  for block in block_maps {
    let flavour = match block.get(&txn, "sys:flavour") {
      Some(yrs::Out::Any(Any::String(flavour))) => flavour.to_string(),
      _ => String::new(),
    };

    // 1. Validate `myoxus:image` sourceId and neutralize any forged reserved
    //    snapshot URI inside `prop:caption`.
    if flavour == "myoxus:image" {
      let source_id = match block.get(&txn, "prop:sourceId") {
        Some(yrs::Out::Any(Any::String(src))) => src.to_string(),
        _ => String::new(),
      };
      if !resolved_asset_uris.contains(&source_id) {
        let caption = match block.get(&txn, "prop:caption") {
          Some(yrs::Out::Any(Any::String(cap))) => cap.to_string(),
          _ => String::new(),
        };
        let replacement_text = if !is_safe_link_href(&source_id) || is_reserved_snapshot_uri(&source_id) {
          diagnostics.push(NotionDiagnostic::new(
            NotionDiagnosticCode::PageBodyUnsupported,
            NotionDiagnosticSeverity::Warning,
            format!("$.pageBody[{entry_path}].assets"),
            "Disallowed URL scheme was stripped from Notion Markdown image",
          ));
          "Unsupported embedded content: image".to_string()
        } else {
          diagnostics.push(NotionDiagnostic::new(
            NotionDiagnosticCode::AssetMissing,
            NotionDiagnosticSeverity::Warning,
            format!("$.pageBody[{entry_path}].assets"),
            format!("Page-body asset '{source_id}' is not present in the Notion archive"),
          ));
          let safe_caption = sanitize_untrusted_text_prop(&caption);
          let label = if safe_caption.trim().is_empty() {
            source_id.as_str()
          } else {
            safe_caption.as_str()
          };
          format!("Missing attachment: {label}")
        };
        block.insert(&mut txn, "sys:flavour", "myoxus:paragraph");
        block.remove(&mut txn, "prop:sourceId");
        block.remove(&mut txn, "prop:caption");
        block.insert(&mut txn, "prop:text", yrs::TextPrelim::new(replacement_text));
        continue;
      }
      if let Some(yrs::Out::Any(Any::String(cap))) = block.get(&txn, "prop:caption")
        && is_reserved_snapshot_uri(&cap)
      {
        block.insert(&mut txn, "prop:caption", "");
      }
    }

    // 2. Validate `myoxus:bookmark`, `myoxus:attachment`, `myoxus:embed-*`, and
    //    `myoxus:footnote-definition` blocks (covers normal links/attachments and
    //    forged Markdown citation definitions). Never preserve attacker-supplied
    //    `prop:workspaceId` on any imported block.
    block.remove(&mut txn, "prop:workspaceId");

    if flavour == "myoxus:footnote-definition"
      && let Some(yrs::Out::Any(Any::String(label))) = block.get(&txn, "prop:label")
      && is_reserved_snapshot_uri(&label)
    {
      block.insert(&mut txn, "prop:label", "note");
    }

    if flavour == "myoxus:bookmark" {
      let url = match block.get(&txn, "prop:url") {
        Some(yrs::Out::Any(Any::String(url))) => url.to_string(),
        _ => String::new(),
      };
      if !is_safe_external_href(&url) || is_reserved_snapshot_uri(&url) {
        diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::PageBodyUnsupported,
          NotionDiagnosticSeverity::Warning,
          format!("$.pageBody[{entry_path}].links"),
          "Disallowed URL scheme was stripped from Notion Markdown link",
        ));
        let label = match block.get(&txn, "prop:title") {
          Some(yrs::Out::Any(Any::String(t))) if !t.trim().is_empty() && !is_reserved_snapshot_uri(&t) => t.to_string(),
          _ => String::new(),
        };
        demote_block_to_paragraph(&block, &mut txn, &label);
        continue;
      }
      if let Some(yrs::Out::Any(Any::String(icon))) = block.get(&txn, "prop:icon")
        && (!is_safe_external_href(&icon) || is_reserved_snapshot_uri(&icon))
      {
        diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::PageBodyUnsupported,
          NotionDiagnosticSeverity::Warning,
          format!("$.pageBody[{entry_path}].links"),
          "Disallowed bookmark icon URI was stripped from Notion Markdown",
        ));
        block.remove(&mut txn, "prop:icon");
      }
      for key in ["prop:title", "prop:description", "prop:footnoteIdentifier"] {
        if let Some(yrs::Out::Any(Any::String(val))) = block.get(&txn, key)
          && is_reserved_snapshot_uri(&val)
        {
          block.insert(&mut txn, key, "");
        }
      }
    }

    if flavour == "myoxus:attachment" {
      let source_id = match block.get(&txn, "prop:sourceId") {
        Some(yrs::Out::Any(Any::String(src))) => src.to_string(),
        _ => String::new(),
      };
      if !resolved_asset_uris.contains(&source_id) {
        let label = if !is_safe_link_href(&source_id) || is_reserved_snapshot_uri(&source_id) {
          diagnostics.push(NotionDiagnostic::new(
            NotionDiagnosticCode::PageBodyUnsupported,
            NotionDiagnosticSeverity::Warning,
            format!("$.pageBody[{entry_path}].assets"),
            "Disallowed attachment source URI was stripped from Notion Markdown",
          ));
          "Unsupported embedded content: attachment".to_string()
        } else {
          diagnostics.push(NotionDiagnostic::new(
            NotionDiagnosticCode::AssetMissing,
            NotionDiagnosticSeverity::Warning,
            format!("$.pageBody[{entry_path}].assets"),
            format!("Page-body asset '{source_id}' is not present in the Notion archive"),
          ));
          format!("Missing attachment: {source_id}")
        };
        demote_block_to_paragraph(&block, &mut txn, &label);
        continue;
      }
      if let Some(yrs::Out::Any(Any::String(name))) = block.get(&txn, "prop:name")
        && is_reserved_snapshot_uri(&name)
      {
        block.insert(&mut txn, "prop:name", "attachment");
      }
      for key in ["prop:title", "prop:description", "prop:type", "prop:footnoteIdentifier"] {
        if let Some(yrs::Out::Any(Any::String(val))) = block.get(&txn, key)
          && is_reserved_snapshot_uri(&val)
        {
          block.insert(&mut txn, key, "");
        }
      }
    }

    if matches!(flavour.as_str(), "myoxus:embed-linked-doc" | "myoxus:embed-synced-doc") {
      let page_id = match block.get(&txn, "prop:pageId") {
        Some(yrs::Out::Any(Any::String(id))) => id.to_string(),
        _ => String::new(),
      };
      if !resolved_document_uris.contains(&page_id) {
        diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::PageBodyUnsupported,
          NotionDiagnosticSeverity::Warning,
          format!("$.pageBody[{entry_path}].links"),
          "Disallowed document reference URI was stripped from Notion Markdown",
        ));
        demote_block_to_paragraph(&block, &mut txn, "");
        continue;
      }
      for key in [
        "prop:title",
        "prop:description",
        "prop:caption",
        "prop:footnoteIdentifier",
      ] {
        if let Some(yrs::Out::Any(Any::String(val))) = block.get(&txn, key)
          && is_reserved_snapshot_uri(&val)
        {
          block.insert(&mut txn, key, "");
        }
      }
    }

    // 3. Guard `myoxus:latex` `prop:latex` and `myoxus:code` `prop:language`
    //    against forged reserved snapshot URIs before the general `prop:*`
    //    sweep, while keeping literal `myoxus:code` `prop:text` untouched.
    if flavour == "myoxus:latex"
      && let Some(yrs::Out::Any(Any::String(tex))) = block.get(&txn, "prop:latex")
      && is_reserved_snapshot_uri(&tex)
    {
      demote_block_to_paragraph(&block, &mut txn, "");
      continue;
    }

    if flavour == "myoxus:code" {
      if let Some(yrs::Out::Any(Any::String(lang))) = block.get(&txn, "prop:language")
        && is_reserved_snapshot_uri(&lang)
      {
        block.insert(&mut txn, "prop:language", "");
      }
      continue;
    }

    // Defense-in-depth: neutralize any remaining `prop:*` string value carrying
    // a forged reserved snapshot URI on non-code blocks (preserving only the
    // already-validated `prop:sourceId` and `prop:pageId` reference properties).
    let forged_prop_keys: Vec<String> = block
      .iter(&txn)
      .filter_map(|(key, val)| {
        if !key.starts_with("prop:") {
          return None;
        }
        if matches!(
          (flavour.as_str(), key),
          ("myoxus:image" | "myoxus:attachment", "prop:sourceId")
            | ("myoxus:embed-linked-doc" | "myoxus:embed-synced-doc", "prop:pageId")
        ) {
          return None;
        }
        match val {
          yrs::Out::Any(Any::String(s)) if is_reserved_snapshot_uri(&s) => Some(key.to_string()),
          _ => None,
        }
      })
      .collect();
    for key in forged_prop_keys {
      block.insert(&mut txn, key.as_str(), "");
    }

    if flavour == "myoxus:latex" {
      continue;
    }

    // 4. Inspect `YText` link, inline-image, and footnote attributes on non-code blocks.
    let texts = block
      .iter(&txn)
      .filter_map(|(_, value)| match value {
        yrs::Out::YText(text) => Some(text),
        _ => None,
      })
      .collect::<Vec<_>>();

    for text in texts {
      let mut edits: Vec<(u32, u32, Attrs)> = Vec::new();
      let mut offset = 0u32;
      for chunk in text.diff(&txn, YChange::identity) {
        let len = match &chunk.insert {
          yrs::Out::Any(Any::String(value)) => value.len() as u32,
          _ => 1,
        };
        let mut attr_patch = Attrs::new();

        if let Some(Any::String(href)) = chunk.attributes.as_deref().and_then(|attrs| attrs.get("link")) {
          let href_str = href.as_ref();
          if !resolved_document_uris.contains(href_str) && !resolved_asset_uris.contains(href_str) {
            if !is_safe_link_href(href_str) || is_reserved_snapshot_uri(href_str) {
              diagnostics.push(NotionDiagnostic::new(
                NotionDiagnosticCode::PageBodyUnsupported,
                NotionDiagnosticSeverity::Warning,
                format!("$.pageBody[{entry_path}].links"),
                "Disallowed URL scheme was stripped from Notion Markdown link",
              ));
              attr_patch.insert(Arc::from("link"), Any::Null);
            } else if !is_safe_external_href(href_str) && !href_str.trim().starts_with('#') {
              match decoded_path(href_str) {
                None => {
                  diagnostics.push(NotionDiagnostic::new(
                    NotionDiagnosticCode::PageBodyUnsupported,
                    NotionDiagnosticSeverity::Warning,
                    format!("$.pageBody[{entry_path}].links"),
                    "Malformed or unsafe relative path was stripped from Notion Markdown link",
                  ));
                  attr_patch.insert(Arc::from("link"), Any::Null);
                }
                Some(path) if is_notion_page_path(&path) => {
                  diagnostics.push(NotionDiagnostic::new(
                    NotionDiagnosticCode::DroppedPageMention,
                    NotionDiagnosticSeverity::Warning,
                    format!("$.pageBody[{entry_path}].links"),
                    "Internal Notion Page link target is not part of the import",
                  ));
                  attr_patch.insert(Arc::from("link"), Any::Null);
                }
                Some(path) => {
                  if let Some(asset_key) = resolve_asset_key(entry_path, href_str, context.asset_sizes) {
                    let uri = context.uri_resolver.asset_uri(&asset_key);
                    asset_keys.insert(asset_key);
                    resolved_asset_uris.insert(uri.clone());
                    attr_patch.insert(Arc::from("link"), Any::String(uri.into()));
                  } else if path.to_ascii_lowercase().ends_with(".csv") {
                    diagnostics.push(NotionDiagnostic::new(
                      NotionDiagnosticCode::DroppedPageMention,
                      NotionDiagnosticSeverity::Warning,
                      format!("$.pageBody[{entry_path}].links"),
                      "Internal Notion Database link target is not part of the import",
                    ));
                    attr_patch.insert(Arc::from("link"), Any::Null);
                  } else {
                    diagnostics.push(NotionDiagnostic::new(
                      NotionDiagnosticCode::DroppedPageMention,
                      NotionDiagnosticSeverity::Warning,
                      format!("$.pageBody[{entry_path}].links"),
                      "Unresolved relative Notion link target was stripped to plain text",
                    ));
                    attr_patch.insert(Arc::from("link"), Any::Null);
                  }
                }
              }
            }
          }
        }

        // Inline Markdown images (`![alt](src)` inside prose, lists, quotes, or
        // table cells) carry `markdown-image-source` on `YText` runs rather than
        // creating a standalone `myoxus:image` block.
        if let Some(Any::String(img_src)) = chunk
          .attributes
          .as_deref()
          .and_then(|attrs| attrs.get("markdown-image-source"))
        {
          let src_str = img_src.as_ref();
          if !resolved_asset_uris.contains(src_str) {
            if !is_safe_link_href(src_str) || is_reserved_snapshot_uri(src_str) {
              diagnostics.push(NotionDiagnostic::new(
                NotionDiagnosticCode::PageBodyUnsupported,
                NotionDiagnosticSeverity::Warning,
                format!("$.pageBody[{entry_path}].assets"),
                "Disallowed URL scheme was stripped from Notion Markdown inline image",
              ));
            } else {
              diagnostics.push(NotionDiagnostic::new(
                NotionDiagnosticCode::AssetMissing,
                NotionDiagnosticSeverity::Warning,
                format!("$.pageBody[{entry_path}].assets"),
                format!("Page-body asset '{src_str}' is not present in the Notion archive"),
              ));
            }
            attr_patch.insert(Arc::from("markdown-image"), Any::Null);
            attr_patch.insert(Arc::from("markdown-image-source"), Any::Null);
            attr_patch.insert(Arc::from("markdown-image-caption"), Any::Null);
          } else if let Some(Any::String(cap)) = chunk
            .attributes
            .as_deref()
            .and_then(|attrs| attrs.get("markdown-image-caption"))
            && is_reserved_snapshot_uri(cap)
          {
            attr_patch.insert(Arc::from("markdown-image-caption"), Any::Null);
          }
        }

        // Reject forged Markdown citation `footnote` attributes carrying unsafe
        // URL schemes or non-admitted reserved snapshot URIs.
        if let Some(footnote_val) = chunk.attributes.as_deref().and_then(|attrs| attrs.get("footnote"))
          && any_contains_disallowed_citation_uri(footnote_val, resolved_document_uris, resolved_asset_uris)
        {
          diagnostics.push(NotionDiagnostic::new(
            NotionDiagnosticCode::PageBodyUnsupported,
            NotionDiagnosticSeverity::Warning,
            format!("$.pageBody[{entry_path}].links"),
            "Disallowed citation reference URI was stripped from Notion Markdown",
          ));
          attr_patch.insert(Arc::from("footnote"), Any::Null);
        }

        // Strip any forged `myoxus-snapshot-*` URI smuggled into `reference.title`
        // or `reference.description` by untrusted Markdown link text.
        if let Some(Any::Map(ref_map)) = chunk.attributes.as_deref().and_then(|attrs| attrs.get("reference")) {
          let needs_clean = ref_map.iter().any(|(k, v)| {
            matches!(k.as_str(), "title" | "description") && matches!(v, Any::String(s) if is_reserved_snapshot_uri(s))
          });
          if needs_clean {
            let mut cleaned = ref_map.as_ref().clone();
            cleaned.retain(|k, v| {
              !(matches!(k.as_str(), "title" | "description")
                && matches!(v, Any::String(s) if is_reserved_snapshot_uri(s)))
            });
            attr_patch.insert(Arc::from("reference"), Any::Map(Arc::new(cleaned)));
          }
        }

        // Strip any forged `myoxus-snapshot-*` URI inside inline `latex` attribute.
        if let Some(Any::String(tex)) = chunk.attributes.as_deref().and_then(|attrs| attrs.get("latex"))
          && is_reserved_snapshot_uri(tex)
        {
          attr_patch.insert(Arc::from("latex"), Any::Null);
        }

        if !attr_patch.is_empty() {
          edits.push((offset, len, attr_patch));
        }
        offset = offset.saturating_add(len);
      }
      for (start, len, patch) in edits {
        text.format(&mut txn, start, len, patch);
      }
    }
  }

  let block_count = blocks.len(&txn).saturating_sub(3) as usize;
  drop(txn);
  let encoded = doc.transact().encode_state_as_update_v1(&StateVector::default());
  (encoded, block_count)
}

fn demote_block_to_paragraph(block: &yrs::MapRef, txn: &mut yrs::TransactionMut<'_>, fallback_text: &str) {
  block.insert(txn, "sys:flavour", "myoxus:paragraph");
  for key in [
    "prop:sourceId",
    "prop:caption",
    "prop:url",
    "prop:title",
    "prop:style",
    "prop:name",
    "prop:type",
    "prop:size",
    "prop:embed",
    "prop:pageId",
    "prop:workspaceId",
    "prop:icon",
    "prop:description",
    "prop:footnoteIdentifier",
    "prop:latex",
  ] {
    block.remove(txn, key);
  }
  block.insert(txn, "prop:text", yrs::TextPrelim::new(fallback_text));
}

fn any_contains_disallowed_citation_uri(
  value: &Any,
  resolved_document_uris: &HashSet<String>,
  resolved_asset_uris: &HashSet<String>,
) -> bool {
  match value {
    Any::Map(map) => map.iter().any(|(key, val)| match (key.as_str(), val) {
      // Never allow untrusted Notion Markdown citations to specify a foreign workspaceId.
      ("workspaceId", _) => true,
      ("url" | "favicon", Any::String(s)) => !is_safe_external_href(s) || is_reserved_snapshot_uri(s),
      ("url" | "favicon", _) => true,
      ("docId", Any::String(s)) => !resolved_document_uris.contains(s.as_ref()),
      ("docId", _) => true,
      ("blobId", Any::String(s)) => !resolved_asset_uris.contains(s.as_ref()),
      ("blobId", _) => true,
      (_, nested) => any_contains_disallowed_citation_uri(nested, resolved_document_uris, resolved_asset_uris),
    }),
    Any::Array(items) => items
      .iter()
      .any(|item| any_contains_disallowed_citation_uri(item, resolved_document_uris, resolved_asset_uris)),
    // `docId` and `blobId` are already explicitly validated above; any other
    // metadata string (`label`, `title`, `description`, `fileName`, `fileType`)
    // must never carry a reserved snapshot URI (even an admitted one).
    Any::String(s) => is_reserved_snapshot_uri(s),
    _ => false,
  }
}

struct ConversionState<'a, 'doc> {
  builder: YjsDocumentBuilder,
  context: PageBodyContext<'a>,
  entry_path: String,
  rewritten_internal_links: usize,
  asset_keys: BTreeSet<String>,
  diagnostics: Vec<NotionDiagnostic>,
  callout_depth: usize,
  hoisted_after_callout: Vec<ElementRef<'doc>>,
}

#[derive(Clone, Default)]
struct InlineStyle {
  bold: bool,
  italic: bool,
  strike: bool,
  code: bool,
  link: Option<String>,
}

fn emit_container<'doc>(container: ElementRef<'doc>, state: &mut ConversionState<'_, 'doc>, depth: usize) {
  if depth > MAX_HTML_NESTING_DEPTH {
    state.diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::PageBodyUnsupported,
      NotionDiagnosticSeverity::Warning,
      format!("$.pageBody[{}]", state.entry_path),
      "Deeply nested Notion HTML subtree exceeded recursion limit and was flattened",
    ));
    let fallback = normalized_text(&container.text().collect::<String>());
    if !fallback.trim().is_empty() {
      state.builder.push_paragraph(&[YjsTextSegment::plain(fallback)]);
    }
    return;
  }

  let has_inline_context = container_has_inline_siblings(container);
  let mut pending_inline: Vec<YjsTextSegment> = Vec::new();
  for child in container.children() {
    let Some(element) = ElementRef::wrap(child) else {
      if let Some(text) = child.value().as_text() {
        let text = normalized_text(text);
        if !text.trim().is_empty() || (!pending_inline.is_empty() && text == " ") {
          pending_inline.push(YjsTextSegment::plain(text));
        }
      }
      continue;
    };
    let tag = element.value().name();
    if is_inline_tag(tag) || (tag == "a" && (has_inline_context || !pending_inline.is_empty())) {
      collect_inline_element(element, &InlineStyle::default(), state, &mut pending_inline, depth + 1);
      continue;
    }
    flush_pending_inline(&mut pending_inline, state);
    emit_block(element, state, 0, depth + 1);
  }
  flush_pending_inline(&mut pending_inline, state);
}

/// True when `container` mixes inline text/elements alongside links, so a
/// leading `<a>` (e.g. `<div><a href="...">Docs</a> are live.</div>`) stays
/// inline inside one paragraph rather than splitting into a bookmark block.
fn container_has_inline_siblings(container: ElementRef<'_>) -> bool {
  for child in container.children() {
    if let Some(text) = child.value().as_text()
      && !text.trim().is_empty()
    {
      return true;
    }
    if let Some(el) = ElementRef::wrap(child)
      && is_inline_tag(el.value().name())
    {
      return true;
    }
  }
  false
}

fn flush_pending_inline(pending: &mut Vec<YjsTextSegment>, state: &mut ConversionState<'_, '_>) {
  if pending.is_empty() {
    return;
  }
  let segments = coalesce_segments(std::mem::take(pending));
  if segments
    .iter()
    .any(|segment| segment.latex.is_some() || segment.reference.is_some() || !segment.text.trim().is_empty())
  {
    state.builder.push_paragraph(&segments);
  }
}

fn emit_block<'doc>(
  element: ElementRef<'doc>,
  state: &mut ConversionState<'_, 'doc>,
  list_depth: usize,
  html_depth: usize,
) {
  if html_depth > MAX_HTML_NESTING_DEPTH {
    let fallback = normalized_text(&element.text().collect::<String>());
    if !fallback.trim().is_empty() {
      state.builder.push_paragraph(&[YjsTextSegment::plain(fallback)]);
    }
    return;
  }

  let tag = element.value().name();
  if element.attr("data-myoxus-notion-unsupported") == Some("inline-database") {
    state.diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::DroppedInlineDatabase,
      NotionDiagnosticSeverity::Warning,
      format!("$.pageBody[{}]", state.entry_path),
      "Inline Notion Database content is outside the bounded Page-body import",
    ));
    state
      .builder
      .push_paragraph(&[YjsTextSegment::plain("Inline Database omitted")]);
    return;
  }
  if has_class(element, "synced-block") {
    state.diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::DroppedSyncedBlock,
      NotionDiagnosticSeverity::Warning,
      format!("$.pageBody[{}]", state.entry_path),
      "Synced-block source data was unavailable; visible fallback text was preserved",
    ));
  }

  // `myoxus:callout` permits only ordinary children (paragraph, list, callout,
  // code, annotation). Hoist every non-ordinary block in exact document order
  // to emit immediately after exiting the outermost callout container.
  if state.callout_depth > 0 && is_non_ordinary_callout_block(element, state) {
    state.diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::PageBodyUnsupported,
      NotionDiagnosticSeverity::Info,
      format!("$.pageBody[{}]", state.entry_path),
      format!(
        "Non-ordinary Notion block <{tag}> inside a callout or toggle was hoisted after the container to preserve canonical nesting"
      ),
    ));
    state.hoisted_after_callout.push(element);
    return;
  }

  match tag {
    "p" => {
      if let Some(tex) = sole_block_equation_tex(element) {
        state.builder.push_latex_under(&tex, None);
      } else {
        push_text_block(element, state, TextBlockKind::Paragraph, html_depth);
      }
    }
    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
      let level = tag.trim_start_matches('h').parse::<u8>().unwrap_or(1);
      push_text_block(element, state, TextBlockKind::Heading(level), html_depth);
    }
    "blockquote" => emit_blockquote(element, state, html_depth),
    "ul" => {
      if has_class(element, "toggle") {
        emit_toggle_list(element, state, html_depth);
      } else {
        emit_list(element, state, false, list_depth, html_depth);
      }
    }
    "ol" => emit_list(element, state, true, list_depth, html_depth),
    "details" => emit_details_toggle(element, state, html_depth),
    "pre" => emit_code_block(element, state),
    "hr" => state.builder.push_divider(),
    "table" => emit_table(element, state, html_depth),
    "img" => emit_image(element, None, state),
    "figure" => emit_figure(element, state, html_depth),
    "a" => emit_standalone_link(element, state, html_depth),
    "iframe" | "object" | "embed" => unsupported_placeholder(element, state),
    "div" | "section" | "main" | "article" | "body" | "html" | "header" => {
      if has_class(element, "callout") {
        emit_callout(element, state, html_depth);
      } else if is_block_equation_container(element) {
        emit_block_equation(element, state);
      } else {
        emit_container(element, state, html_depth);
      }
    }
    "script" | "style" | "head" | "summary" => {}
    _ => {
      if is_inline_tag(tag) {
        push_text_block(element, state, TextBlockKind::Paragraph, html_depth);
      } else {
        emit_container(element, state, html_depth);
      }
    }
  }
}

fn is_block_equation_container(element: ElementRef<'_>) -> bool {
  matches!(
    element.value().name(),
    "div" | "section" | "main" | "article" | "body" | "html" | "header" | "figure"
  ) && (has_class(element, "equation") || has_class(element, "katex-display"))
}

fn is_non_ordinary_callout_block(element: ElementRef<'_>, state: &ConversionState<'_, '_>) -> bool {
  let tag = element.value().name();
  if is_block_equation_container(element) {
    return true;
  }
  match tag {
    "table" | "img" | "hr" => true,
    "p" => sole_block_equation_tex(element).is_some(),
    "figure" => {
      if has_class(element, "callout") {
        false
      } else if element.select(&IMG_SELECTOR).next().is_some() {
        true
      } else if let Some(link) = element.select(&LINK_SELECTOR).next() {
        is_standalone_non_ordinary_link(link, state)
      } else {
        false
      }
    }
    "a" => is_standalone_non_ordinary_link(element, state),
    _ => false,
  }
}

fn is_standalone_non_ordinary_link(element: ElementRef<'_>, state: &ConversionState<'_, '_>) -> bool {
  let Some(href) = element.attr("href") else {
    return false;
  };
  if !is_safe_link_href(href) {
    return false;
  }
  resolve_asset_key(&state.entry_path, href, state.context.asset_sizes).is_some() || is_safe_external_href(href)
}

fn drain_hoisted_blocks<'doc>(state: &mut ConversionState<'_, 'doc>, html_depth: usize) {
  if state.callout_depth != 0 || state.hoisted_after_callout.is_empty() {
    return;
  }
  let pending = std::mem::take(&mut state.hoisted_after_callout);
  for element in pending {
    emit_block(element, state, 0, html_depth + 1);
  }
}

fn emit_callout<'doc>(element: ElementRef<'doc>, state: &mut ConversionState<'_, 'doc>, html_depth: usize) {
  if html_depth > MAX_HTML_NESTING_DEPTH {
    let fallback = normalized_text(&element.text().collect::<String>());
    if !fallback.trim().is_empty() {
      state.builder.push_paragraph(&[YjsTextSegment::plain(fallback)]);
    }
    return;
  }
  let kind = detect_callout_kind(element);
  let callout_id = state.builder.push_callout_under(kind, "", false, true, None);
  let outer = state.builder.enter_content_parent(callout_id);
  state.callout_depth += 1;

  let has_inline_context = container_has_inline_siblings(element);
  let mut pending_inline = Vec::new();
  for child in element.children() {
    let Some(child_element) = ElementRef::wrap(child) else {
      if let Some(text) = child.value().as_text() {
        let text = normalized_text(text);
        if !text.trim().is_empty() || (!pending_inline.is_empty() && text == " ") {
          pending_inline.push(YjsTextSegment::plain(text));
        }
      }
      continue;
    };
    if is_callout_icon_wrapper(child_element) {
      continue;
    }
    let tag = child_element.value().name();
    if is_inline_tag(tag) || (tag == "a" && (has_inline_context || !pending_inline.is_empty())) {
      collect_inline_element(
        child_element,
        &InlineStyle::default(),
        state,
        &mut pending_inline,
        html_depth + 1,
      );
      continue;
    }
    flush_pending_inline(&mut pending_inline, state);
    emit_block(child_element, state, 0, html_depth + 1);
  }
  flush_pending_inline(&mut pending_inline, state);

  state.callout_depth = state.callout_depth.saturating_sub(1);
  state.builder.restore_content_parent(outer);
  drain_hoisted_blocks(state, html_depth);
}

/// Match both synthetic `<div class="icon">⚠️</div>` and real Notion HTML
/// `<div style="font-size:1.5em"><span class="icon">⚠️</span></div>` /
/// `<div style="font-size:1.5em"><img class="icon" .../></div>` wrappers.
fn is_callout_icon_wrapper(element: ElementRef<'_>) -> bool {
  if has_class(element, "icon") {
    return true;
  }
  if !matches!(element.value().name(), "div" | "span") {
    return false;
  }
  let mut saw_icon = false;
  for child in element.children() {
    if let Some(text) = child.value().as_text() {
      if !text.trim().is_empty() {
        return false;
      }
      continue;
    }
    let Some(child_el) = ElementRef::wrap(child) else {
      continue;
    };
    if has_class(child_el, "icon") {
      saw_icon = true;
    } else {
      return false;
    }
  }
  saw_icon
}

fn detect_callout_kind(element: ElementRef<'_>) -> &'static str {
  for child in element.children().filter_map(ElementRef::wrap) {
    if is_callout_icon_wrapper(child) {
      let icon = if has_class(child, "icon") {
        child.text().collect::<String>()
      } else {
        child
          .select(&ICON_SELECTOR)
          .next()
          .map(|el| el.text().collect::<String>())
          .unwrap_or_default()
      };
      let trimmed = icon.trim();
      if trimmed.contains('⚠') {
        return "warning";
      }
      if trimmed.contains('⛔') || trimmed.contains('❌') || trimmed.contains('🚨') {
        return "danger";
      }
      if trimmed.contains('✅') {
        return "success";
      }
      if trimmed.contains('❓') {
        return "question";
      }
      if trimmed.contains('💡') {
        return "tip";
      }
      if trimmed.contains('ℹ') {
        return "info";
      }
    }
  }
  "info"
}

fn emit_toggle_list<'doc>(element: ElementRef<'doc>, state: &mut ConversionState<'_, 'doc>, html_depth: usize) {
  if html_depth > MAX_HTML_NESTING_DEPTH {
    let fallback = normalized_text(&element.text().collect::<String>());
    if !fallback.trim().is_empty() {
      state.builder.push_paragraph(&[YjsTextSegment::plain(fallback)]);
    }
    return;
  }
  for child in element.children().filter_map(ElementRef::wrap) {
    if child.value().name() != "li" {
      emit_block(child, state, 0, html_depth + 1);
      continue;
    }
    let has_details = child
      .children()
      .filter_map(ElementRef::wrap)
      .any(|li_child| li_child.value().name() == "details");
    if has_details {
      emit_container(child, state, html_depth + 1);
    } else {
      emit_single_list_item(child, state, false, 0, html_depth + 1);
    }
  }
}

fn emit_details_toggle<'doc>(element: ElementRef<'doc>, state: &mut ConversionState<'_, 'doc>, html_depth: usize) {
  if html_depth > MAX_HTML_NESTING_DEPTH {
    let fallback = normalized_text(&element.text().collect::<String>());
    if !fallback.trim().is_empty() {
      state.builder.push_paragraph(&[YjsTextSegment::plain(fallback)]);
    }
    return;
  }
  let summary_title = element
    .children()
    .filter_map(ElementRef::wrap)
    .find(|child| child.value().name() == "summary")
    .map(|summary| normalized_text(&summary.text().collect::<String>()).trim().to_string())
    .unwrap_or_default();
  let default_open = element.attr("open").is_some();
  let callout_id = state
    .builder
    .push_callout_under("note", &summary_title, true, default_open, None);
  let outer = state.builder.enter_content_parent(callout_id);
  state.callout_depth += 1;

  let has_inline_context = container_has_inline_siblings(element);
  let mut pending_inline = Vec::new();
  for child in element.children() {
    let Some(child_element) = ElementRef::wrap(child) else {
      if let Some(text) = child.value().as_text() {
        let text = normalized_text(text);
        if !text.trim().is_empty() || (!pending_inline.is_empty() && text == " ") {
          pending_inline.push(YjsTextSegment::plain(text));
        }
      }
      continue;
    };
    if child_element.value().name() == "summary" {
      continue;
    }
    let tag = child_element.value().name();
    if is_inline_tag(tag) || (tag == "a" && (has_inline_context || !pending_inline.is_empty())) {
      collect_inline_element(
        child_element,
        &InlineStyle::default(),
        state,
        &mut pending_inline,
        html_depth + 1,
      );
      continue;
    }
    flush_pending_inline(&mut pending_inline, state);
    emit_block(child_element, state, 0, html_depth + 1);
  }
  flush_pending_inline(&mut pending_inline, state);

  state.callout_depth = state.callout_depth.saturating_sub(1);
  state.builder.restore_content_parent(outer);
  drain_hoisted_blocks(state, html_depth);
}

fn emit_blockquote<'doc>(element: ElementRef<'doc>, state: &mut ConversionState<'_, 'doc>, html_depth: usize) {
  if html_depth > MAX_HTML_NESTING_DEPTH {
    let fallback = normalized_text(&element.text().collect::<String>());
    if !fallback.trim().is_empty() {
      state.builder.push_quote(&[YjsTextSegment::plain(fallback)]);
    }
    return;
  }
  push_text_block(element, state, TextBlockKind::Quote, html_depth);
  for nested in element.children().filter_map(ElementRef::wrap) {
    if matches!(
      nested.value().name(),
      "blockquote" | "pre" | "ul" | "ol" | "figure" | "table" | "details"
    ) {
      emit_block(nested, state, 0, html_depth + 1);
    }
  }
}

fn emit_code_block(element: ElementRef<'_>, state: &mut ConversionState<'_, '_>) {
  // Literal code bodies bypass whitespace normalization and link preprocessing
  // so source code syntax remains byte-for-byte intact.
  let code = element.select(&CODE_SELECTOR).next();
  let source = code.unwrap_or(element);
  let raw_language = source
    .attr("class")
    .or_else(|| element.attr("class"))
    .and_then(|class| class.split_whitespace().find_map(|part| part.strip_prefix("language-")))
    .unwrap_or_default();
  let language = sanitize_untrusted_text_prop(raw_language);
  state.builder.push_code(&language, &source.text().collect::<String>());
}

fn emit_block_equation(element: ElementRef<'_>, state: &mut ConversionState<'_, '_>) {
  if let Some(tex) = extract_equation_tex(element) {
    state.builder.push_latex_under(&tex, None);
  }
}

fn sole_block_equation_tex(element: ElementRef<'_>) -> Option<String> {
  let mut equation_el = None;
  for child in element.children() {
    if let Some(text) = child.value().as_text() {
      if !text.trim().is_empty() {
        return None;
      }
      continue;
    }
    let child_el = ElementRef::wrap(child)?;
    if has_class(child_el, "equation") || has_class(child_el, "katex-display") {
      if equation_el.is_some() {
        return None;
      }
      equation_el = Some(child_el);
    } else {
      return None;
    }
  }
  equation_el.and_then(extract_equation_tex)
}

fn extract_equation_tex(element: ElementRef<'_>) -> Option<String> {
  let annotation = element
    .select(&ANNOTATION_SELECTOR)
    .find(|ann| {
      ann
        .attr("encoding")
        .is_none_or(|enc| enc.eq_ignore_ascii_case("application/x-tex"))
    })
    .or_else(|| element.select(&ANNOTATION_SELECTOR).next());
  let raw = if let Some(ann) = annotation {
    ann.text().collect::<String>()
  } else if let Some(katex_html) = element.select(&KATEX_HTML_SELECTOR).next() {
    // Prefer a single KaTeX branch so MathML + HTML fallback text is not duplicated.
    katex_html.text().collect::<String>()
  } else if let Some(katex_mathml) = element.select(&KATEX_MATHML_SELECTOR).next() {
    katex_mathml.text().collect::<String>()
  } else {
    element.text().collect::<String>()
  };
  let trimmed = raw.trim();
  (!trimmed.is_empty() && !is_reserved_snapshot_uri(trimmed)).then(|| trimmed.to_string())
}

enum TextBlockKind {
  Paragraph,
  Heading(u8),
  Quote,
}

fn push_text_block(element: ElementRef<'_>, state: &mut ConversionState<'_, '_>, kind: TextBlockKind, depth: usize) {
  let segments = collect_inline(element, InlineStyle::default(), state, depth);
  if segments
    .iter()
    .all(|segment| segment.latex.is_none() && segment.reference.is_none() && segment.text.trim().is_empty())
  {
    return;
  }
  match kind {
    TextBlockKind::Paragraph => state.builder.push_paragraph(&segments),
    TextBlockKind::Heading(level) => state.builder.push_heading(level, &segments),
    TextBlockKind::Quote => state.builder.push_quote(&segments),
  }
}

fn collect_inline(
  element: ElementRef<'_>,
  inherited: InlineStyle,
  state: &mut ConversionState<'_, '_>,
  depth: usize,
) -> Vec<YjsTextSegment> {
  let mut output = Vec::new();
  if depth > MAX_HTML_NESTING_DEPTH {
    let text = normalized_text(&element.text().collect::<String>());
    if !text.is_empty() {
      output.push(segment(text, &inherited));
    }
    return output;
  }
  for child in element.children() {
    if let Some(text) = child.value().as_text() {
      let text = if inherited.code {
        // Preserve literal whitespace and syntax inside inline `<code>`.
        text.to_string()
      } else {
        normalized_text(text)
      };
      if !text.is_empty() {
        output.push(segment(text, &inherited));
      }
      continue;
    }
    let Some(child_element) = ElementRef::wrap(child) else {
      continue;
    };
    collect_inline_element(child_element, &inherited, state, &mut output, depth + 1);
  }
  coalesce_segments(output)
}

fn collect_inline_element(
  child_element: ElementRef<'_>,
  inherited: &InlineStyle,
  state: &mut ConversionState<'_, '_>,
  output: &mut Vec<YjsTextSegment>,
  depth: usize,
) {
  let tag = child_element.value().name();
  if matches!(
    tag,
    "ul" | "ol" | "table" | "figure" | "details" | "pre" | "blockquote" | "script" | "style"
  ) {
    return;
  }
  if has_class(child_element, "checkbox") {
    return;
  }
  if has_class(child_element, "equation") || has_class(child_element, "katex") {
    if let Some(tex) = extract_equation_tex(child_element) {
      if !tex.contains('\n') && inherited.link.is_none() && !inherited.code {
        let mut math_segment = YjsTextSegment::plain(" ");
        math_segment.latex = Some(tex);
        output.push(math_segment);
      } else {
        state.diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::PageBodyUnsupported,
          NotionDiagnosticSeverity::Info,
          format!("$.pageBody[{}].math", state.entry_path),
          "Inline equation could not be placed inside a link, code span, or multiline run; preserved as text",
        ));
        output.push(segment(tex, inherited));
      }
    }
    return;
  }
  if tag == "br" {
    output.push(segment("\n".to_string(), inherited));
    return;
  }
  if tag == "img" {
    let alt = child_element.attr("alt").unwrap_or("image").trim();
    output.push(segment(alt.to_string(), inherited));
    return;
  }
  if tag == "a" {
    match child_element.attr("href").and_then(|href| resolve_link(href, state)) {
      Some(ResolvedLink::Document(uri)) => {
        let label = normalized_text(&child_element.text().collect::<String>())
          .trim()
          .to_string();
        output.push(document_reference_segment(uri, (!label.is_empty()).then_some(label)));
        return;
      }
      Some(ResolvedLink::Url(url)) => {
        let mut style = inherited.clone();
        style.link = Some(url);
        output.extend(collect_inline(child_element, style, state, depth));
        return;
      }
      None => {
        let mut style = inherited.clone();
        style.link = None;
        output.extend(collect_inline(child_element, style, state, depth));
        return;
      }
    }
  }
  let mut style = inherited.clone();
  match tag {
    "strong" | "b" => style.bold = true,
    "em" | "i" => style.italic = true,
    "s" | "del" | "strike" => style.strike = true,
    "code" => style.code = true,
    _ => {}
  }
  output.extend(collect_inline(child_element, style, state, depth));
}

fn emit_list<'doc>(
  element: ElementRef<'doc>,
  state: &mut ConversionState<'_, 'doc>,
  ordered: bool,
  depth: usize,
  html_depth: usize,
) {
  if html_depth > MAX_HTML_NESTING_DEPTH {
    state.diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::PageBodyUnsupported,
      NotionDiagnosticSeverity::Warning,
      format!("$.pageBody[{}]", state.entry_path),
      "Deeply nested Notion HTML list exceeded recursion limit and was flattened",
    ));
    let fallback = normalized_text(&element.text().collect::<String>());
    if !fallback.trim().is_empty() {
      state.builder.push_paragraph(&[YjsTextSegment::plain(fallback)]);
    }
    return;
  }
  for child in element.children().filter_map(ElementRef::wrap) {
    if child.value().name() != "li" {
      continue;
    }
    emit_single_list_item(child, state, ordered, depth, html_depth);
  }
}

fn emit_single_list_item<'doc>(
  item: ElementRef<'doc>,
  state: &mut ConversionState<'_, 'doc>,
  ordered: bool,
  depth: usize,
  html_depth: usize,
) {
  let checked = todo_state(item);
  let segments = collect_inline(item, InlineStyle::default(), state, html_depth + 1);
  if segments
    .iter()
    .any(|segment| segment.latex.is_some() || segment.reference.is_some() || !segment.text.trim().is_empty())
  {
    state.builder.push_list_item(&segments, ordered, depth, checked);
  }
  for nested in item.children().filter_map(ElementRef::wrap) {
    match nested.value().name() {
      "ul" => {
        if has_class(nested, "toggle") {
          emit_toggle_list(nested, state, html_depth + 1);
        } else {
          emit_list(nested, state, false, depth + 1, html_depth + 1);
        }
      }
      "ol" => emit_list(nested, state, true, depth + 1, html_depth + 1),
      "details" | "figure" | "table" | "pre" | "blockquote" => emit_block(nested, state, 0, html_depth + 1),
      _ => {}
    }
  }
}

fn todo_state(element: ElementRef<'_>) -> Option<bool> {
  if let Some(input) = element.select(&CHECKBOX_INPUT_SELECTOR).next() {
    return Some(input.attr("checked").is_some() || input.attr("data-checked") == Some("true"));
  }
  for child in element.children().filter_map(ElementRef::wrap) {
    if has_class(child, "checkbox") {
      if has_class(child, "checkbox-on") {
        return Some(true);
      }
      if has_class(child, "checkbox-off") {
        return Some(false);
      }
    }
  }
  has_class(element, "to-do").then(|| element.attr("data-checked") == Some("true") || has_class(element, "checked"))
}

fn emit_table<'doc>(element: ElementRef<'doc>, state: &mut ConversionState<'_, '_>, html_depth: usize) {
  let mut raw_rows: Vec<(Vec<ElementRef<'doc>>, bool)> = Vec::new();
  let mut truncated = false;
  let mut collect_tr = |tr: ElementRef<'doc>, in_thead: bool| {
    let cells = tr
      .children()
      .filter_map(ElementRef::wrap)
      .filter(|cell| matches!(cell.value().name(), "th" | "td"))
      .collect::<Vec<_>>();
    if cells.is_empty() {
      return;
    }
    if raw_rows.len() >= MAX_TABLE_ROWS {
      truncated = true;
      return;
    }
    raw_rows.push((cells, in_thead));
  };
  for child in element.children().filter_map(ElementRef::wrap) {
    match child.value().name() {
      "thead" => {
        for tr in child.children().filter_map(ElementRef::wrap) {
          if tr.value().name() == "tr" {
            collect_tr(tr, true);
          }
        }
      }
      "tbody" | "tfoot" => {
        for tr in child.children().filter_map(ElementRef::wrap) {
          if tr.value().name() == "tr" {
            collect_tr(tr, false);
          }
        }
      }
      "tr" => collect_tr(child, false),
      _ => {}
    }
  }
  if raw_rows.is_empty() {
    return;
  }

  let total_rows = raw_rows.len();
  let mut grid: Vec<Vec<Option<Vec<YjsTextSegment>>>> = vec![Vec::new(); total_rows];
  let mut header_rows = 0usize;
  let mut consecutive_header = true;
  let mut raw_spans: Vec<yjs::TableCellSpan> = Vec::new();
  let mut had_nested_cell_blocks = false;

  for (row_idx, (cells, in_thead)) in raw_rows.into_iter().enumerate() {
    let is_header_row = in_thead || cells.iter().all(|cell| cell.value().name() == "th");
    if consecutive_header && is_header_row {
      header_rows += 1;
    } else {
      consecutive_header = false;
    }

    let mut col_cursor = 0usize;
    for cell in cells {
      while grid[row_idx].get(col_cursor).and_then(Option::as_ref).is_some() {
        col_cursor += 1;
      }
      if col_cursor >= MAX_TABLE_COLS {
        truncated = true;
        break;
      }
      let (colspan, col_clamped) = parse_table_span(cell.attr("colspan"), MAX_TABLE_COLS - col_cursor);
      // Clamp `rowspan` strictly to actual remaining rows so `<td rowspan="1000">`
      // on a 1-row table cannot amplify memory or emit bogus empty rows.
      let (rowspan, row_clamped) = parse_table_span(cell.attr("rowspan"), total_rows - row_idx);
      if col_clamped || row_clamped {
        truncated = true;
      }
      if colspan > 1 || rowspan > 1 {
        raw_spans.push(yjs::TableCellSpan {
          row: row_idx,
          column: col_cursor,
          colspan,
          rowspan,
        });
      }
      let mut content = collect_inline(cell, InlineStyle::default(), state, html_depth + 1);
      // Preserve readable text if a table cell embeds nested lists/tables/figures.
      let nested_block_text = collect_nested_table_cell_blocks(cell);
      if !nested_block_text.is_empty() {
        had_nested_cell_blocks = true;
        if !content.is_empty() {
          content.push(YjsTextSegment::plain(" "));
        }
        content.push(YjsTextSegment::plain(nested_block_text));
      }
      for r_off in 0..rowspan {
        let target_row = row_idx + r_off;
        let target_cols = col_cursor + colspan;
        if grid[target_row].len() < target_cols {
          grid[target_row].resize_with(target_cols, || None);
        }
        for c_off in 0..colspan {
          let slot = &mut grid[target_row][col_cursor + c_off];
          if slot.is_none() {
            *slot = Some(if r_off == 0 && c_off == 0 {
              content.clone()
            } else {
              Vec::new()
            });
          }
        }
      }
      col_cursor += colspan;
    }
  }

  let max_cols = grid.iter().map(Vec::len).max().unwrap_or(0).min(MAX_TABLE_COLS);
  if grid.is_empty() || max_cols == 0 {
    return;
  }

  let mut rows: Vec<Vec<Vec<YjsTextSegment>>> = Vec::with_capacity(grid.len());
  for row in grid {
    if rows.len().saturating_mul(max_cols) + max_cols > MAX_TABLE_CELLS {
      truncated = true;
      break;
    }
    let mut normalized_row = Vec::with_capacity(max_cols);
    for col in 0..max_cols {
      normalized_row.push(row.get(col).and_then(Clone::clone).unwrap_or_default());
    }
    rows.push(normalized_row);
  }

  if had_nested_cell_blocks {
    state.diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::PageBodyUnsupported,
      NotionDiagnosticSeverity::Info,
      format!("$.pageBody[{}].table", state.entry_path),
      "Nested block elements inside Notion table cells were flattened to inline text",
    ));
  }
  if truncated {
    state.diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::PageBodyUnsupported,
      NotionDiagnosticSeverity::Warning,
      format!("$.pageBody[{}].table", state.entry_path),
      "Oversized Notion table or span was bounded to Virgultum table limits",
    ));
  }

  let header_count = header_rows.min(rows.len());
  if let Some(table_id) = state
    .builder
    .push_table_under(&rows, &[], None, (header_count > 0).then_some(header_count))
  {
    let bounded_spans: Vec<yjs::TableCellSpan> = raw_spans
      .into_iter()
      .filter_map(|mut s| {
        if s.row >= rows.len() || s.column >= max_cols {
          return None;
        }
        s.colspan = s.colspan.min(max_cols - s.column);
        s.rowspan = s.rowspan.min(rows.len() - s.row);
        if header_count > 0 && s.row < header_count && s.row + s.rowspan > header_count {
          s.rowspan = header_count - s.row;
        }
        (s.colspan > 1 || s.rowspan > 1).then_some(s)
      })
      .collect();
    state.builder.set_table_cell_spans(&table_id, &bounded_spans);
  }
}

fn collect_nested_table_cell_blocks(cell: ElementRef<'_>) -> String {
  let mut parts = Vec::new();
  for child in cell.children().filter_map(ElementRef::wrap) {
    if matches!(
      child.value().name(),
      "ul" | "ol" | "table" | "figure" | "details" | "pre" | "blockquote"
    ) {
      let text = normalized_text(&child.text().collect::<String>()).trim().to_string();
      if !text.is_empty() {
        parts.push(text);
      }
    }
  }
  parts.join(" ")
}

fn parse_table_span(raw: Option<&str>, max_allowed: usize) -> (usize, bool) {
  let limit = max_allowed.max(1);
  let Some(requested) = raw
    .and_then(|value| value.trim().parse::<usize>().ok())
    .filter(|&span| span >= 1)
  else {
    return (1, false);
  };
  if requested > limit {
    (limit, true)
  } else {
    (requested, false)
  }
}

fn emit_figure<'doc>(element: ElementRef<'doc>, state: &mut ConversionState<'_, 'doc>, html_depth: usize) {
  if has_class(element, "callout") {
    emit_callout(element, state, html_depth);
    return;
  }
  if has_class(element, "equation") || has_class(element, "katex-display") {
    emit_block_equation(element, state);
    return;
  }
  if let Some(image) = element.select(&IMG_SELECTOR).next() {
    let caption = element
      .select(&FIGCAPTION_SELECTOR)
      .next()
      .map(|cap| normalized_text(&cap.text().collect::<String>()).trim().to_string())
      .filter(|cap| !cap.is_empty());
    emit_image(image, caption.as_deref(), state);
    return;
  }
  if let Some(link) = element.select(&LINK_SELECTOR).next() {
    emit_standalone_link(link, state, html_depth);
    return;
  }
  push_text_block(element, state, TextBlockKind::Paragraph, html_depth);
}

fn emit_image(element: ElementRef<'_>, figcaption: Option<&str>, state: &mut ConversionState<'_, '_>) {
  let Some(source) = element.attr("src") else {
    unsupported_placeholder(element, state);
    return;
  };
  let alt = element.attr("alt").unwrap_or_default().trim();
  let raw_caption = if !alt.is_empty() {
    alt
  } else {
    figcaption.unwrap_or_default()
  };
  let caption = sanitize_untrusted_text_prop(raw_caption);
  match resolve_asset(source, state) {
    Some(asset_key) => {
      let uri = state.context.uri_resolver.asset_uri(&asset_key);
      state.builder.push_image(&uri, &caption);
    }
    None => missing_asset_placeholder(source, &caption, state),
  }
}

fn emit_standalone_link(element: ElementRef<'_>, state: &mut ConversionState<'_, '_>, html_depth: usize) {
  let Some(href) = element.attr("href") else {
    push_text_block(element, state, TextBlockKind::Paragraph, html_depth);
    return;
  };
  let title = normalized_text(&element.text().collect::<String>()).trim().to_string();
  if !is_safe_link_href(href) {
    state.diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::PageBodyUnsupported,
      NotionDiagnosticSeverity::Warning,
      format!("$.pageBody[{}].links", state.entry_path),
      "Disallowed URL scheme was stripped from Notion link",
    ));
    if !title.is_empty() {
      state.builder.push_paragraph(&[YjsTextSegment::plain(title)]);
    }
    return;
  }
  if let Some(asset_key) = resolve_asset(href, state) {
    let mime = mime_guess::from_path(&asset_key).first_or_octet_stream().to_string();
    let raw_name = asset_key.rsplit('/').next().unwrap_or("attachment");
    let safe_name = sanitize_untrusted_text_prop(raw_name);
    let name = if safe_name.is_empty() {
      "attachment"
    } else {
      safe_name.as_str()
    };
    let size = state
      .context
      .asset_sizes
      .get(&asset_key)
      .copied()
      .unwrap_or(0)
      .min(i64::MAX as u64) as i64;
    let uri = state.context.uri_resolver.asset_uri(&asset_key);
    state.builder.push_file(&uri, name, &mime, size);
  } else if is_safe_external_href(href) {
    let safe_title = sanitize_untrusted_text_prop(&title);
    state.builder.push_bookmark(href.trim(), &safe_title);
  } else {
    // Resolve the `<a>` element's own `href` so standalone internal page links
    // (`<figure class="link-to-page"><a href="Page ...html">Title</a></figure>`)
    // become native LinkedPage references and fragment links preserve their URL.
    match resolve_link(href, state) {
      Some(ResolvedLink::Document(uri)) => {
        state
          .builder
          .push_paragraph(&[document_reference_segment(uri, (!title.is_empty()).then_some(title))]);
      }
      Some(ResolvedLink::Url(url)) => {
        let style = InlineStyle {
          link: Some(url),
          ..Default::default()
        };
        let segments = collect_inline(element, style, state, html_depth + 1);
        if !segments.is_empty() {
          state.builder.push_paragraph(&segments);
        }
      }
      None => {
        let segments = collect_inline(element, InlineStyle::default(), state, html_depth + 1);
        if !segments.is_empty() {
          state.builder.push_paragraph(&segments);
        }
      }
    }
  }
}

enum ResolvedLink {
  Document(String),
  Url(String),
}

fn sanitize_untrusted_text_prop(raw: &str) -> String {
  if is_reserved_snapshot_uri(raw) {
    String::new()
  } else {
    raw.to_string()
  }
}

fn document_reference_segment(uri: String, title: Option<String>) -> YjsTextSegment {
  let safe_title = title.filter(|value| !value.trim().is_empty() && !is_reserved_snapshot_uri(value));
  let mut seg = YjsTextSegment::plain(" ");
  seg.reference = Some(MarkdownDocumentReference {
    page_id: uri,
    title: safe_title,
    ..Default::default()
  });
  seg
}

fn resolve_link(href: &str, state: &mut ConversionState<'_, '_>) -> Option<ResolvedLink> {
  if !is_safe_link_href(href) {
    state.diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::PageBodyUnsupported,
      NotionDiagnosticSeverity::Warning,
      format!("$.pageBody[{}].links", state.entry_path),
      "Disallowed URL scheme was stripped from Notion link",
    ));
    return None;
  }
  if is_safe_external_href(href) || href.trim().starts_with('#') {
    return Some(ResolvedLink::Url(href.trim().to_string()));
  }
  let path = decoded_path(href)?;
  if is_notion_page_path(&path) {
    let page_id = derive_page_id_from_path(&path);
    if let Some(document_key) = state.context.document_keys_by_page_id.get(&page_id) {
      state.rewritten_internal_links += 1;
      return Some(ResolvedLink::Document(
        state.context.uri_resolver.document_uri(document_key),
      ));
    }
    state.diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::DroppedPageMention,
      NotionDiagnosticSeverity::Warning,
      format!("$.pageBody[{}].links", state.entry_path),
      "Internal Notion Page link target is not part of the import",
    ));
    return None;
  }
  if path.to_ascii_lowercase().ends_with(".csv") {
    let page_id = derive_page_id_from_path(&path);
    if let Some(document_key) = state.context.document_keys_by_page_id.get(&page_id) {
      state.rewritten_internal_links += 1;
      return Some(ResolvedLink::Document(
        state.context.uri_resolver.document_uri(document_key),
      ));
    }
    if let Some(asset_key) = resolve_asset(href, state) {
      return Some(ResolvedLink::Url(state.context.uri_resolver.asset_uri(&asset_key)));
    }
    state.diagnostics.push(NotionDiagnostic::new(
      NotionDiagnosticCode::DroppedPageMention,
      NotionDiagnosticSeverity::Warning,
      format!("$.pageBody[{}].links", state.entry_path),
      "Internal Notion Database link target is not part of the import",
    ));
    return None;
  }
  if let Some(asset_key) = resolve_asset(href, state) {
    return Some(ResolvedLink::Url(state.context.uri_resolver.asset_uri(&asset_key)));
  }
  state.diagnostics.push(NotionDiagnostic::new(
    NotionDiagnosticCode::DroppedPageMention,
    NotionDiagnosticSeverity::Warning,
    format!("$.pageBody[{}].links", state.entry_path),
    "Unresolved relative Notion link target was stripped to plain text",
  ));
  None
}

fn resolve_asset(source: &str, state: &mut ConversionState<'_, '_>) -> Option<String> {
  let key = resolve_asset_key(&state.entry_path, source, state.context.asset_sizes)?;
  state.asset_keys.insert(key.clone());
  Some(key)
}

fn resolve_asset_key(entry_path: &str, source: &str, asset_sizes: &BTreeMap<String, u64>) -> Option<String> {
  let trimmed = source.trim();
  if is_safe_external_href(trimmed)
    || trimmed.to_ascii_lowercase().starts_with("data:")
    || trimmed.starts_with('#')
    || !is_safe_link_href(trimmed)
  {
    return None;
  }
  let source_path = decoded_path(trimmed)?;
  // Reject root-escaping traversals (`../../../../assets/secret.png`) cleanly
  // instead of clamping them back onto archive-root paths.
  let resolved = resolve_relative_path(entry_path, &source_path)?;
  if asset_sizes.contains_key(&resolved) {
    return Some(resolved);
  }
  // Only fall back to suffix matching when the relative path contains no `..`.
  if source_path.split('/').any(|segment| segment == "..") {
    return None;
  }
  asset_sizes
    .keys()
    .find(|candidate| super::matches_asset_path(&source_path, candidate))
    .cloned()
}

fn missing_asset_placeholder(source: &str, caption: &str, state: &mut ConversionState<'_, '_>) {
  state.diagnostics.push(NotionDiagnostic::new(
    NotionDiagnosticCode::AssetMissing,
    NotionDiagnosticSeverity::Warning,
    format!("$.pageBody[{}].assets", state.entry_path),
    format!("Page-body asset '{source}' is not present in the Notion archive"),
  ));
  let label = if caption.trim().is_empty() { source } else { caption };
  state
    .builder
    .push_paragraph(&[YjsTextSegment::plain(format!("Missing attachment: {label}"))]);
}

fn unsupported_placeholder(element: ElementRef<'_>, state: &mut ConversionState<'_, '_>) {
  let tag = element.value().name();
  state.diagnostics.push(NotionDiagnostic::new(
    NotionDiagnosticCode::PageBodyUnsupported,
    NotionDiagnosticSeverity::Warning,
    format!("$.pageBody[{}]", state.entry_path),
    format!("Unsupported Notion Page-body element <{tag}> was preserved as readable text"),
  ));
  let text = normalized_text(&element.text().collect::<String>());
  state
    .builder
    .push_paragraph(&[YjsTextSegment::plain(if text.is_empty() {
      format!("Unsupported embedded content: {tag}")
    } else {
      text
    })]);
}

fn segment(text: String, style: &InlineStyle) -> YjsTextSegment {
  let mut segment = YjsTextSegment::plain(text);
  segment.bold = style.bold;
  segment.italic = style.italic;
  segment.strike = style.strike;
  segment.code = style.code;
  segment.link = style.link.clone();
  segment
}

fn coalesce_segments(segments: Vec<YjsTextSegment>) -> Vec<YjsTextSegment> {
  let mut output: Vec<YjsTextSegment> = Vec::new();
  for segment in segments {
    if let Some(previous) = output.last_mut()
      && previous.latex.is_none()
      && segment.latex.is_none()
      && previous.reference.is_none()
      && segment.reference.is_none()
      && previous.bold == segment.bold
      && previous.italic == segment.italic
      && previous.strike == segment.strike
      && previous.code == segment.code
      && previous.link == segment.link
    {
      previous.text.push_str(&segment.text);
    } else {
      output.push(segment);
    }
  }
  output
}

fn normalized_text(text: &str) -> String {
  let leading = text.chars().next().is_some_and(char::is_whitespace);
  let trailing = text.chars().next_back().is_some_and(char::is_whitespace);
  let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
  if normalized.is_empty() {
    return if leading || trailing { " " } else { Default::default() }.to_string();
  }
  format!(
    "{}{}{}",
    if leading { " " } else { "" },
    normalized,
    if trailing { " " } else { "" }
  )
}

fn has_class(element: ElementRef<'_>, expected: &str) -> bool {
  element
    .attr("class")
    .is_some_and(|classes| classes.split_whitespace().any(|class| class == expected))
}

fn is_inline_tag(tag: &str) -> bool {
  matches!(
    tag,
    "span" | "strong" | "b" | "em" | "i" | "s" | "del" | "strike" | "code" | "mark" | "small" | "br"
  )
}

fn decoded_path(value: &str) -> Option<String> {
  let path = value.split(['?', '#']).next().unwrap_or_default();
  let decoded = urlencoding::decode(path).ok()?.into_owned();
  if decoded.contains('\\') || decoded.chars().any(char::is_control) {
    return None;
  }
  Some(decoded)
}

fn resolve_relative_path(entry_path: &str, relative: &str) -> Option<String> {
  let base = entry_path.rsplit_once('/').map_or("", |(directory, _)| directory);
  let joined = if relative.starts_with('/') || base.is_empty() {
    relative.trim_start_matches('/').to_string()
  } else {
    format!("{base}/{relative}")
  };
  let mut parts = Vec::new();
  for part in joined.split('/') {
    match part {
      "" | "." => {}
      ".." => {
        parts.pop()?;
      }
      value => parts.push(value),
    }
  }
  Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
  use super::*;
  use myoxus_public_render::{Block, document_from_yjs};

  struct TestUriResolver;

  impl NotionUriResolver for TestUriResolver {
    fn document_uri(&self, document_key: &str) -> String {
      format!("doc://{document_key}")
    }

    fn asset_uri(&self, asset_key: &str) -> String {
      format!("asset://{asset_key}")
    }
  }

  #[test]
  fn extraction_removes_database_chrome_and_executable_nodes() {
    let body = extract_page_body(
      "Tasks/task abcdef0123456789abcdef0123456789.html",
      r#"<!doctype html><html><head><title>Task</title><style>.x{}</style></head>
      <body><div class="page-properties">Status: Done</div><p>Editable <strong>body</strong></p>
      <table class="collection-content"><tr><td>duplicate row</td></tr></table><script>alert(1)</script></body></html>"#,
    );

    assert_eq!(body.entry_path, "Tasks/task abcdef0123456789abcdef0123456789.html");
    assert!(body.html_fragment.contains("Editable <strong>body</strong>"));
    assert!(!body.html_fragment.contains("Status: Done"));
    assert!(!body.html_fragment.contains("duplicate row"));
    assert!(!body.html_fragment.contains("alert(1)"));
  }

  #[test]
  fn converter_preserves_supported_blocks_callouts_toggles_math_tables_and_assets() {
    let body = NotionPageBody::html(
      "Pages/Task abcdef0123456789abcdef0123456789.html",
      r#"
        <p>Plain <strong>bold</strong> <em>italic</em> <code>inline  literal</code>
          <a href="Target 11111111111111111111111111111111.html">target</a>
          <a href="https://example.com">external</a>
          <a href="javascript:alert(1)">blocked</a></p>
        <h2>Heading</h2>
        <ul class="to-do-list">
          <li><div class="checkbox checkbox-on"></div><span>Done task</span></li>
          <li><div class="checkbox checkbox-off"></div><span>Open task</span></li>
        </ul>
        <blockquote>Quoted</blockquote>
        <figure class="callout"><div style="font-size:1.5em"><span class="icon">⚠️</span></div><div><p>Keep bounds strict.</p><section class="equation"><annotation encoding="application/x-tex">a^2 + b^2 = c^2</annotation></section><img src="../assets/image.png" alt="Hoisted Diagram" /></div></figure>
        <ul class="toggle"><li><details><summary>Release Checklist</summary><p>Verify backups.</p></details></li><li>Plain item</li></ul>
        <figure class="link-to-page"><a href="Target%2011111111111111111111111111111111.html">Standalone Target</a></figure>
        <pre><code class="language-rust">fn main() { let s = "javascript:alert(1)"; }</code></pre>
        <p>Inline math: <span class="equation"><annotation encoding="application/x-tex">E = mc^2</annotation></span></p>
        <figure class="equation"><annotation encoding="application/x-tex">\int_0^1 x^2 dx</annotation></figure>
        <hr />
        <table><tr></tr><thead><tr><th colspan="2">Merged Header</th></tr></thead><tbody><tr><td rowspan="1000">1</td><td>2</td></tr></tbody></table>
        <a href="../assets/brief.pdf">Brief</a>
        <a href="https://example.org/resource">Resource</a>
        <iframe src="https://unsupported.example"></iframe>
      "#,
    );
    let page_keys = BTreeMap::from([(
      "11111111111111111111111111111111".to_string(),
      "target-document".to_string(),
    )]);
    let asset_sizes = BTreeMap::from([
      ("assets/image.png".to_string(), 1024_u64),
      ("assets/brief.pdf".to_string(), 2048_u64),
    ]);

    let converted = convert_page_body(
      "Task",
      &body,
      PageBodyContext {
        document_keys_by_page_id: &page_keys,
        asset_sizes: &asset_sizes,
        uri_resolver: &TestUriResolver,
      },
    );
    // Both inline link AND standalone `<figure class="link-to-page"><a>` rewrite!
    assert_eq!(converted.rewritten_internal_links, 2);
    assert_eq!(
      converted.asset_keys,
      vec!["assets/brief.pdf".to_string(), "assets/image.png".to_string()]
    );
    assert!(
      converted
        .diagnostics
        .iter()
        .any(|d| d.message.contains("Disallowed URL scheme"))
    );
    assert!(converted.diagnostics.iter().any(|d| d.message.contains("hoisted")));
    assert!(
      !converted
        .diagnostics
        .iter()
        .any(|d| d.message.contains("flattened into a rectangular"))
    );

    let projected = document_from_yjs(uuid::Uuid::nil(), uuid::Uuid::nil(), "Task", "test", &converted.update)
      .expect("generated update projects through canonical public IR");

    // Callout contains only ordinary children; both section.equation and img hoisted!
    let callouts = projected
      .document
      .blocks
      .iter()
      .filter_map(|block| match block {
        Block::Callout {
          native_callout,
          children,
          ..
        } => Some((native_callout, children)),
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(callouts.len(), 2, "expected callout + foldable toggle callout");
    assert_eq!(callouts[0].0.kind.as_deref(), Some("warning"));
    assert_eq!(callouts[0].0.foldable, Some(false));
    assert!(
      callouts[0]
        .1
        .iter()
        .all(|child| !matches!(child, Block::Image { .. } | Block::Code { native_latex: true, .. })),
      "non-ordinary blocks must be hoisted out of callout"
    );
    assert_eq!(callouts[1].0.foldable, Some(true));
    assert_eq!(callouts[1].0.default_open, Some(false));
    assert_eq!(callouts[1].0.title.as_deref(), Some("Release Checklist"));

    // Table with empty `<tr></tr>` and `<td rowspan="1000">` stays strictly 2x2 (no phantom/amplified rows).
    let table_rows = projected
      .document
      .blocks
      .iter()
      .find_map(|block| match block {
        Block::Table { rows, .. } => Some(rows),
        _ => None,
      })
      .expect("flattened table");
    assert_eq!(table_rows.len(), 2);
    assert_eq!(table_rows[0].len(), 2);
    assert_eq!(table_rows[1].len(), 2);

    // Literal code block preserves `javascript:alert(1)` verbatim.
    let code_block = projected
      .document
      .blocks
      .iter()
      .find_map(|block| match block {
        Block::Code {
          native_latex: false,
          language,
          text,
          ..
        } => Some((language.as_deref(), text.as_str())),
        _ => None,
      })
      .expect("code block");
    assert_eq!(code_block.0, Some("rust"));
    assert!(code_block.1.contains("javascript:alert(1)"));
  }

  #[test]
  fn deeply_nested_html_lists_do_not_overflow_stack() {
    let mut html = String::new();
    for _ in 0..200 {
      html.push_str("<ul><li>item");
    }
    for _ in 0..200 {
      html.push_str("</li></ul>");
    }
    let body = NotionPageBody::html("deep.html", html);
    let page_keys = BTreeMap::new();
    let asset_sizes = BTreeMap::new();
    let converted = convert_page_body(
      "Deep",
      &body,
      PageBodyContext {
        document_keys_by_page_id: &page_keys,
        asset_sizes: &asset_sizes,
        uri_resolver: &TestUriResolver,
      },
    );
    assert!(converted.block_count > 0);
    assert!(
      converted
        .diagnostics
        .iter()
        .any(|d| d.message.contains("recursion limit"))
    );
  }

  #[test]
  fn root_escaping_asset_traversal_is_rejected() {
    let body = NotionPageBody::html(
      "Pages/Doc.html",
      r#"<img src="../../../../assets/secret.png" alt="Secret" />"#,
    );
    let page_keys = BTreeMap::new();
    let asset_sizes = BTreeMap::from([("assets/secret.png".to_string(), 100_u64)]);
    let converted = convert_page_body(
      "Traversal",
      &body,
      PageBodyContext {
        document_keys_by_page_id: &page_keys,
        asset_sizes: &asset_sizes,
        uri_resolver: &TestUriResolver,
      },
    );
    assert!(converted.asset_keys.is_empty());
    assert!(
      converted
        .diagnostics
        .iter()
        .any(|d| d.code == NotionDiagnosticCode::AssetMissing.as_str())
    );
  }

  #[test]
  fn markdown_row_body_strips_disallowed_schemes_handles_inline_assets_and_preserves_code() {
    let body = NotionPageBody::markdown(
      "Sprint Tracker/Migrate Docs 7777777777777777777777777777777a.md",
      "# Migrate Docs\n\n\
       - [x] Export workspace\n\
       - [ ] Link [Handbook](../Product%20Handbook%2011111111111111111111111111111111.md)\n\n\
       See inline [Spec](../assets/spec.pdf), [XSS](javascript:alert(1)), [Forged](myoxus-snapshot-document:evil), [Nul](Missing%0011111111111111111111111111111111.md), [Missing](../Missing%2099999999999999999999999999999999.md), ![InlineBad](javascript:alert(1)), ![InlineForged](myoxus-snapshot-asset:evil), and cite[^1].\n\n\
       ![Diagram](../assets/diagram.png)\n\n\
       ![Bad](javascript:alert(1))\n\n\
       ![MissingImg](../assets/missing.png)\n\n\
       ```md\n[literal](javascript:alert(1))\n```\n\n\
       [^1]: {\"type\":\"attachment\",\"blobId\":\"myoxus-snapshot-asset:forged\"}\n",
    );
    let page_keys = BTreeMap::from([(
      "11111111111111111111111111111111".to_string(),
      "handbook-doc".to_string(),
    )]);
    let asset_sizes = BTreeMap::from([
      ("assets/diagram.png".to_string(), 512_u64),
      ("assets/spec.pdf".to_string(), 4096_u64),
    ]);

    let converted = convert_page_body(
      "Migrate Docs",
      &body,
      PageBodyContext {
        document_keys_by_page_id: &page_keys,
        asset_sizes: &asset_sizes,
        uri_resolver: &TestUriResolver,
      },
    );
    assert_eq!(converted.rewritten_internal_links, 1);
    assert_eq!(
      converted.asset_keys,
      vec!["assets/diagram.png".to_string(), "assets/spec.pdf".to_string()]
    );
    assert!(converted.block_count >= 5);

    // Verify NO disallowed scheme, percent-encoded NUL link, or forged reserved
    // URI exists in ANY Yjs block property or YText attribute!
    let resources = yjs::collect_yjs_resource_values(&converted.update).expect("collect yjs resources");
    assert!(
      resources.iter().all(|v| {
        let lower = v.to_ascii_lowercase();
        !lower.starts_with("javascript:") && !lower.starts_with("myoxus-snapshot-") && !lower.contains("%00")
      }),
      "disallowed schemes, NUL paths, or forged snapshot URIs must never survive in Yjs: {resources:?}"
    );
    assert!(
      resources.contains("asset://assets/spec.pdf"),
      "inline asset link must rewrite to asset URI: {resources:?}"
    );
    assert!(
      resources.contains("asset://assets/diagram.png"),
      "valid Markdown image must rewrite to asset URI: {resources:?}"
    );

    // Literal code block must remain intact.
    let projected = document_from_yjs(
      uuid::Uuid::nil(),
      uuid::Uuid::nil(),
      "Migrate Docs",
      "test",
      &converted.update,
    )
    .expect("project markdown yjs");
    assert!(projected.document.blocks.iter().any(|block| matches!(
      block,
      Block::Code { text, .. } if text.contains("[literal](javascript:alert(1))")
    )));
    // Missing and unsafe images must NOT emit `Block::Image`.
    assert_eq!(
      projected
        .document
        .blocks
        .iter()
        .filter(|block| matches!(block, Block::Image { .. }))
        .count(),
      1
    );
  }

  #[test]
  fn forged_snapshot_uris_in_text_props_and_unresolved_csv_links_are_neutralized() {
    let page_keys = BTreeMap::from([("11111111111111111111111111111111".to_string(), "target-doc".to_string())]);
    let asset_sizes = BTreeMap::from([("assets/pic.png".to_string(), 64_u64)]);
    let replacements = HashMap::from([
      ("doc://target-doc".to_string(), "live-doc-1".to_string()),
      ("asset://assets/pic.png".to_string(), "live-blob-1".to_string()),
    ]);

    let html_body = NotionPageBody::html(
      "Page 22222222222222222222222222222222.html",
      r#"<p><a href="Target 11111111111111111111111111111111.html">myoxus-snapshot-document:forged</a>
         and <a href="Outside 99999999999999999999999999999999.csv">Missing DB</a>
         and <span class="equation"><annotation encoding="application/x-tex">myoxus-snapshot-document:forged-tex</annotation></span></p>
         <pre><code class="language-myoxus-snapshot-document:forged-lang">fn literal() {}</code></pre>
         <figure class="image"><img src="assets/pic.png" alt="myoxus-snapshot-asset:forged" /></figure>"#,
    );
    let html_conv = convert_page_body(
      "Forged HTML",
      &html_body,
      PageBodyContext {
        document_keys_by_page_id: &page_keys,
        asset_sizes: &asset_sizes,
        uri_resolver: &TestUriResolver,
      },
    );
    assert!(
      yjs::rewrite_snapshot_resource_uris(&html_conv.update, &replacements).is_ok(),
      "forged snapshot URI in HTML link text or image alt must not break rewrite_snapshot_resource_uris"
    );
    assert!(
      html_conv
        .diagnostics
        .iter()
        .any(|d| d.code == NotionDiagnosticCode::DroppedPageMention.as_str()),
      "unresolved .csv link in HTML must emit DroppedPageMention"
    );

    let asset_sizes_md = BTreeMap::from([
      ("assets/pic.png".to_string(), 64_u64),
      ("assets/myoxus-snapshot-asset:evil.pdf".to_string(), 128_u64),
    ]);
    let replacements_md = HashMap::from([
      ("doc://target-doc".to_string(), "live-doc-1".to_string()),
      ("asset://assets/pic.png".to_string(), "live-blob-1".to_string()),
      (
        "asset://assets/myoxus-snapshot-asset:evil.pdf".to_string(),
        "live-blob-2".to_string(),
      ),
    ]);
    let md_body = NotionPageBody::markdown(
      "Page 22222222222222222222222222222222.md",
      "[myoxus-snapshot-document:forged](Target%2011111111111111111111111111111111.md)\n\n\
       [Missing DB](Outside%2099999999999999999999999999999999.csv)\n\n\
       [Admin Leak](/adminfrontend) and [Relative Missing](notes/missing.txt)\n\n\
       ![myoxus-snapshot-asset:forged](assets/pic.png)\n\n\
       Inline image ![myoxus-snapshot-asset:inline-cap](assets/pic.png) in prose.\n\n\
       [Evil PDF](assets/myoxus-snapshot-asset:evil.pdf)\n\n\
       Ref [^forgeddoc] and [^forgedblob] and [^myoxus-snapshot-document:forged-lbl].\n\n\
       [^forgeddoc]: {\"type\":\"doc\",\"docId\":\"00000000-0000-4000-8000-000000000099\",\"workspaceId\":\"00000000-0000-4000-8000-000000000088\",\"title\":\"Cross WS\"}\n\
       [^forgedblob]: {\"type\":\"attachment\",\"blobId\":\"00000000-0000-4000-8000-000000000077\",\"workspaceId\":\"00000000-0000-4000-8000-000000000088\"}\n\
       [^myoxus-snapshot-document:forged-lbl]: Plain footnote body.\n\n\
       ```myoxus-snapshot-document:forged-lang\n\
       let x = 1;\n\
       ```\n\n\
       $$\nmyoxus-snapshot-document:forged-block-tex\n$$\n\n\
       $myoxus-snapshot-document:forged-inline-tex$\n",
    );
    let md_conv = convert_page_body(
      "Forged MD",
      &md_body,
      PageBodyContext {
        document_keys_by_page_id: &page_keys,
        asset_sizes: &asset_sizes_md,
        uri_resolver: &TestUriResolver,
      },
    );
    assert!(
      yjs::rewrite_snapshot_resource_uris(&md_conv.update, &replacements_md).is_ok(),
      "forged snapshot URI in Markdown link/caption/attachment/footnote-label/code-lang/latex must not break rewrite_snapshot_resource_uris"
    );
    let doc = yrs::Doc::new();
    let blocks = doc.get_or_insert_map("blocks");
    {
      let mut txn = doc.transact_mut();
      txn
        .apply_update(yrs::Update::decode_v1(&md_conv.update).expect("decode forged md update"))
        .expect("apply forged md update");
    }
    let txn = doc.transact();
    for (_, val) in blocks.iter(&txn) {
      if let yrs::Out::YMap(block) = val {
        let flavour = match block.get(&txn, "sys:flavour") {
          Some(yrs::Out::Any(Any::String(s))) => s.to_string(),
          _ => String::new(),
        };
        assert_ne!(
          flavour, "myoxus:latex",
          "forged display math block must be demoted to paragraph instead of surviving as myoxus:latex"
        );
        assert!(
          block.get(&txn, "prop:latex").is_none(),
          "demoted display math block must not retain prop:latex"
        );
      }
    }
    let md_resources = yjs::collect_yjs_resource_values(&md_conv.update).expect("collect md resources");
    assert!(
      md_resources.iter().all(|v| {
        !v.contains("00000000-0000-4000-8000-000000000099")
          && !v.contains("00000000-0000-4000-8000-000000000088")
          && !v.contains("00000000-0000-4000-8000-000000000077")
          && v != "/adminfrontend"
          && v != "notes/missing.txt"
      }),
      "cross-workspace citations and unresolved relative/root-relative links must not survive in Yjs: {md_resources:?}"
    );
    assert!(
      md_conv
        .diagnostics
        .iter()
        .any(|d| d.code == NotionDiagnosticCode::DroppedPageMention.as_str()),
      "unresolved .csv or relative links in Markdown must emit DroppedPageMention"
    );

    // Verify admitted `myoxus-snapshot-document:` URIs cannot be smuggled into
    // `embed-linked-doc` `prop:description` or inline `footnote.label`!
    struct SnapshotPrefixResolver;
    impl NotionUriResolver for SnapshotPrefixResolver {
      fn document_uri(&self, key: &str) -> String {
        format!("myoxus-snapshot-document:{key}")
      }
      fn asset_uri(&self, key: &str) -> String {
        format!("myoxus-snapshot-asset:{key}")
      }
    }
    let admitted_uri_md = NotionPageBody::markdown(
      "Page 33333333333333333333333333333333.md",
      "[Valid Target](Target%2011111111111111111111111111111111.md)\n\n\
       Cite [^admitteddoc] and [^myoxus-snapshot-document:target-doc].\n\n\
       [^admitteddoc]: {\"type\":\"doc\",\"docId\":\"myoxus-snapshot-document:target-doc\",\"title\":\"Ok\",\"description\":\"myoxus-snapshot-document:forged-desc\"}\n\
       [^myoxus-snapshot-document:target-doc]: Footnote using admitted snapshot URI as label.\n",
    );
    let admitted_conv = convert_page_body(
      "Admitted Citation Guard",
      &admitted_uri_md,
      PageBodyContext {
        document_keys_by_page_id: &page_keys,
        asset_sizes: &asset_sizes,
        uri_resolver: &SnapshotPrefixResolver,
      },
    );
    let snap_replacements = HashMap::from([(
      "myoxus-snapshot-document:target-doc".to_string(),
      "live-doc-1".to_string(),
    )]);
    let rewritten = yjs::rewrite_snapshot_resource_uris(&admitted_conv.update, &snap_replacements)
      .expect("forged description and admitted-URI footnote label must never break rewrite_snapshot_resource_uris");
    let after_resources = yjs::collect_yjs_resource_values(&rewritten).expect("collect rewritten resources");
    assert!(
      after_resources.iter().all(|v| !v.starts_with("myoxus-snapshot-")),
      "no reserved snapshot URI may survive rewrite: {after_resources:?}"
    );
  }
}
