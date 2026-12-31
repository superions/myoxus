// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Standalone SSR HTML renderer for publicly published `WordDocument` pages (`WD-04f`).
//!
//! Renders strictly read-only, comment-free, `No Markup` paginated page images
//! plus a PDF download link inside the canonical public page shell. Never emits
//! `.docx` download links, comments, or tracked-change markup.

use crate::catalog::HtmlRenderer;
use crate::html::{HtmlRenderOptions, HtmlRenderOutput, RenderedBody, esc_attr, render_shell};
use crate::ir::DocumentBadge;
use crate::seo::SeoMetadata;
use crate::site_shell::TocEntry;
use uuid::Uuid;

/// One rendered page image slot inside a public `WordDocument` SSR page.
#[derive(Debug, Clone, PartialEq)]
pub struct PublicWordPage {
  pub page_index: usize,
  pub width_pt: f32,
  pub height_pt: f32,
  pub image_url: String,
}

/// One outline jump link targeting a rendered page anchor (`#word-page-{i}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicWordOutlineItem {
  pub title: String,
  pub level: u8,
  pub page_index: usize,
}

/// Read-only projection of a publicly published `WordDocument` (`No Markup`,
/// zero comments, zero `.docx` reference).
#[derive(Debug, Clone)]
pub struct PublicWordDocument {
  pub workspace_id: Uuid,
  pub doc_id: Uuid,
  pub title: String,
  pub metadata_badges: Vec<DocumentBadge>,
  pub pages: Vec<PublicWordPage>,
  pub outline: Vec<PublicWordOutlineItem>,
  pub pdf_url: String,
}

/// Render a standalone SSR HTML read-only viewer for a published `WordDocument`.
pub fn render_word_document_html(
  renderer: &HtmlRenderer,
  doc: &PublicWordDocument,
  options: &HtmlRenderOptions,
) -> Result<HtmlRenderOutput, String> {
  let title = if doc.title.trim().is_empty() {
    "Document"
  } else {
    doc.title.trim()
  };
  let seo = SeoMetadata {
    title: title.to_string(),
    description: format!("{} ({} pages)", title, doc.pages.len()),
    canonical_url: options.canonical_url.clone(),
    noindex: options.noindex,
  };

  let mut body_html = String::new();
  body_html.push_str("<div class=\"public-word-doc\">");
  body_html.push_str("<div class=\"public-word-toolbar\" role=\"region\" aria-label=\"Document actions\">");
  body_html.push_str(&format!(
    "<a class=\"public-word-pdf-link\" href=\"{}\" rel=\"nofollow\">PDF</a>",
    esc_attr(&doc.pdf_url)
  ));
  body_html.push_str("</div>");

  if doc.pages.is_empty() {
    body_html.push_str("<p class=\"public-word-empty\">No pages available.</p>");
  } else {
    body_html.push_str("<div class=\"public-word-pages\">");
    for page in &doc.pages {
      let page_num = page.page_index + 1;
      let width = page.width_pt.max(1.0).round() as u32;
      let height = page.height_pt.max(1.0).round() as u32;
      body_html.push_str(&format!(
        "<figure id=\"word-page-{idx}\" class=\"public-word-page\" data-page-index=\"{idx}\">\
           <img src=\"{src}\" alt=\"{alt}\" width=\"{width}\" height=\"{height}\" loading=\"{loading}\" decoding=\"async\" />\
         </figure>",
        idx = page.page_index,
        src = esc_attr(&page.image_url),
        alt = esc_attr(&format!("{title} — Page {page_num}")),
        width = width,
        height = height,
        loading = if page.page_index == 0 { "eager" } else { "lazy" },
      ));
    }
    body_html.push_str("</div>");
  }
  body_html.push_str("</div>");

  let toc: Vec<TocEntry> = doc
    .outline
    .iter()
    .map(|item| TocEntry {
      id: format!("word-page-{}", item.page_index),
      level: item.level.clamp(1, 6),
      title: item.title.clone(),
    })
    .collect();

  let public_root_href = if options.snapshot_relative_links {
    "../index.html".to_string()
  } else {
    format!("/public/{}", doc.workspace_id)
  };

  render_shell(
    renderer,
    seo,
    &RenderedBody { html: body_html, toc },
    options,
    &renderer.labels(&options.locale).public_document,
    title,
    &doc.metadata_badges,
    &public_root_href,
    false,
  )
}
