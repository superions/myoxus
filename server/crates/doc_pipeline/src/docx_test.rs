// SPDX-License-Identifier: AGPL-3.0-or-later

use std::sync::Arc;

use craft_wordmodel::{Block, Cell, CharProps, Document, ParaProps, Paragraph, Part, PartKind, Row, Table};

use super::*;

fn sample_document() -> Document {
  let mut doc = Document::new();
  doc.core.title = "Architecture Specification".into();
  doc.core.creator = "Myoxus Team".into();

  let mut heading = Paragraph::with_text("Overview", CharProps::default());
  heading.props = ParaProps {
    style: Some("Heading1".into()),
    outline_level: Some(0),
    ..Default::default()
  };

  let mut body = Paragraph::with_text("Unified Office parsing via craft-libs.", CharProps::default());
  body
    .insert_object(
      body.text.len(),
      craft_wordmodel::InlineObject::NoteRef {
        id: 1,
        kind: craft_wordmodel::para::NoteKind::Footnote,
        custom: String::new(),
      },
      &CharProps::default(),
    )
    .expect("insert footnote ref");

  let table = Table {
    rows: vec![
      Row {
        cells: vec![Cell::with_text("Format"), Cell::with_text("Status")],
        ..Default::default()
      },
      Row {
        cells: vec![Cell::with_text("ODT"), Cell::with_text("Supported")],
        ..Default::default()
      },
    ],
    ..Default::default()
  };

  doc.body = vec![
    Arc::new(Block::Para(heading)),
    Arc::new(Block::Para(body)),
    Arc::new(Block::Table(table)),
  ];
  doc.parts.insert(
    1,
    Part {
      kind: PartKind::Footnote,
      blocks: vec![Arc::new(Block::Para(Paragraph::with_text(
        "Footnote detail for RAG.",
        CharProps::default(),
      )))],
      body: Default::default(),
    },
  );
  doc
}

#[test]
fn parse_docx_extracts_headings_paragraphs_tables_footnotes_and_metadata() {
  let bytes = craft_docx::write(&sample_document()).expect("write docx");
  let parsed = parse_docx(&bytes).expect("parse docx");
  assert_eq!(parsed.format, DocumentFormat::Docx);
  assert_eq!(parsed.title.as_deref(), Some("Architecture Specification"));
  assert_eq!(parsed.metadata.get("creator").map(String::as_str), Some("Myoxus Team"));
  assert!(
    parsed
      .chunks
      .iter()
      .any(|c| c.chunk_type == ChunkType::Heading && c.content == "# Overview")
  );
  assert!(
    parsed
      .chunks
      .iter()
      .any(|c| c.chunk_type == ChunkType::Table && c.content.contains("| Format | Status |"))
  );
  assert!(parsed.text.contains("Footnote detail for RAG."));
}

#[test]
fn parse_doc_odt_fodt_and_rtf_through_shared_codecs() {
  let doc_model = sample_document();

  let doc_bytes = craft_doc_binary::write(&doc_model).expect("write doc");
  let parsed_doc = parse_office(&doc_bytes, DocumentFormat::Doc).expect("parse doc");
  assert_eq!(parsed_doc.format, DocumentFormat::Doc);
  assert!(parsed_doc.text.contains("Unified Office parsing via craft-libs."));
  assert!(parsed_doc.chunks.iter().any(|c| c.chunk_type == ChunkType::Table));

  let odt_bytes = craft_odf::text::export(&doc_model).expect("export odt");
  let parsed_odt = parse_office(&odt_bytes, DocumentFormat::Odt).expect("parse odt");
  assert_eq!(parsed_odt.format, DocumentFormat::Odt);
  assert!(parsed_odt.text.contains("Unified Office parsing via craft-libs."));
  assert!(parsed_odt.chunks.iter().any(|c| c.chunk_type == ChunkType::Table));

  let fodt_bytes = craft_odf::text::export_flat(&doc_model).expect("export fodt");
  let parsed_fodt = parse_office(&fodt_bytes, DocumentFormat::Odt).expect("parse fodt");
  assert_eq!(parsed_fodt.format, DocumentFormat::Odt);
  assert!(parsed_fodt.text.contains("Unified Office parsing via craft-libs."));

  let rtf_bytes = br"{\rtf1\ansi\pard\outlinelevel0 Intro\par\pard Hello RTF chunk!\par}";
  let parsed_rtf = parse_office(rtf_bytes, DocumentFormat::Rtf).expect("parse rtf");
  assert_eq!(parsed_rtf.format, DocumentFormat::Rtf);
  assert!(parsed_rtf.text.contains("Hello RTF chunk!"));
}

#[test]
fn encrypted_docx_and_odt_return_pipeline_error_encrypted() {
  let doc_model = sample_document();

  let plain_docx = craft_docx::write(&doc_model).expect("write docx");
  let encrypted_docx = craft_docx::encrypt(&plain_docx, "secret").expect("encrypt docx");
  assert!(matches!(
    parse_office(&encrypted_docx, DocumentFormat::Docx),
    Err(PipelineError::Encrypted)
  ));

  let plain_odt = craft_odf::text::export(&doc_model).expect("export odt");
  let encrypted_odt = craft_odf::text::encrypt(&plain_odt, "secret").expect("encrypt odt");
  assert!(matches!(
    parse_office(&encrypted_odt, DocumentFormat::Odt),
    Err(PipelineError::Encrypted)
  ));
}

#[test]
fn empty_docx_returns_no_content() {
  let empty = Document::new();
  let bytes = craft_docx::write(&empty).expect("write empty docx");
  assert!(matches!(parse_docx(&bytes), Err(PipelineError::NoContent)));
}

#[test]
fn excludes_deleted_hidden_and_unreferenced_footnotes_and_preserves_chunk_offsets() {
  let mut doc = Document::new();
  doc.core.title = "Redaction Guard".into();

  let mut para = Paragraph::with_text("Visible ", CharProps::default());
  para.text.push_str("DeletedSecret ");
  para.runs.push(craft_wordmodel::para::Run {
    len: "DeletedSecret ".len(),
    props: CharProps {
      del: Some(1),
      ..Default::default()
    },
  });
  para.text.push_str("HiddenSecret ");
  para.runs.push(craft_wordmodel::para::Run {
    len: "HiddenSecret ".len(),
    props: CharProps {
      hidden: Some(true),
      ..Default::default()
    },
  });
  para.text.push_str("Keep");
  para.runs.push(craft_wordmodel::para::Run {
    len: "Keep".len(),
    props: CharProps::default(),
  });
  para
    .insert_object(
      para.text.len(),
      InlineObject::Field {
        instr: "DATE".into(),
        result: " 2026-12-06".into(),
        locked: false,
        dirty: false,
        code: false,
        form: String::new(),
      },
      &CharProps::default(),
    )
    .unwrap();

  let second = Paragraph::with_text("Second paragraph.", CharProps::default());
  doc.body = vec![Arc::new(Block::Para(para)), Arc::new(Block::Para(second))];
  // Orphaned footnote never referenced in visible body must not leak into RAG text.
  doc.parts.insert(
    99,
    Part {
      kind: PartKind::Footnote,
      blocks: vec![Arc::new(Block::Para(Paragraph::with_text(
        "OrphanedNoteSecret",
        CharProps::default(),
      )))],
      body: Default::default(),
    },
  );

  let parsed = extract_document(&doc, DocumentFormat::Docx).expect("extract");
  assert!(parsed.text.contains("Visible Keep 2026-12-06"), "{}", parsed.text);
  assert!(!parsed.text.contains("DeletedSecret"), "{}", parsed.text);
  assert!(!parsed.text.contains("HiddenSecret"), "{}", parsed.text);
  assert!(!parsed.text.contains("OrphanedNoteSecret"), "{}", parsed.text);

  for chunk in &parsed.chunks {
    let start = chunk.start_offset.expect("start_offset");
    let end = chunk.end_offset.expect("end_offset");
    assert_eq!(
      &parsed.text[start..end],
      chunk.content,
      "chunk slice must match content exactly"
    );
  }

  // Encrypted `.docx` is classified as Docx (not Doc) even under `application/msword`.
  let plain_docx = craft_docx::write(&sample_document()).unwrap();
  let encrypted_docx = craft_docx::encrypt(&plain_docx, "pw").unwrap();
  assert_eq!(
    crate::router::detect_format(&encrypted_docx, None),
    DocumentFormat::Docx
  );
  let parser = crate::pipeline::DefaultDocumentParser::new(crate::pipeline::ParserConfig::default());
  assert!(matches!(
    parser.parse(&encrypted_docx, "application/msword; charset=binary", "locked.bin"),
    Err(PipelineError::Encrypted)
  ));
}

#[test]
fn outline_level_demotion_and_multiline_table_cells_are_handled_accurately() {
  let mut doc = Document::new();
  let styles = Arc::make_mut(&mut doc.styles);
  styles.styles.push(craft_wordmodel::Style {
    id: "Normal".into(),
    name: "Normal".into(),
    kind: craft_wordmodel::StyleKind::Paragraph,
    para: ParaProps {
      outline_level: Some(9),
      ..Default::default()
    },
    ..Default::default()
  });
  styles.styles.push(craft_wordmodel::Style {
    id: "Title".into(),
    name: "Title".into(),
    kind: craft_wordmodel::StyleKind::Paragraph,
    based_on: Some("Normal".into()),
    ..Default::default()
  });
  styles.styles.push(craft_wordmodel::Style {
    id: "DemotedHeading1".into(),
    name: "Heading 1".into(),
    kind: craft_wordmodel::StyleKind::Paragraph,
    based_on: Some("Heading1".into()),
    para: ParaProps {
      outline_level: Some(9),
      ..Default::default()
    },
    ..Default::default()
  });
  styles.styles.push(craft_wordmodel::Style {
    id: "DerivedDocTitle".into(),
    name: "Document Title".into(),
    kind: craft_wordmodel::StyleKind::Paragraph,
    based_on: Some("Title".into()),
    ..Default::default()
  });
  styles.styles.push(craft_wordmodel::Style {
    id: "GermanH1".into(),
    name: "Überschrift 1".into(),
    kind: craft_wordmodel::StyleKind::Paragraph,
    based_on: Some("Normal".into()),
    ..Default::default()
  });

  let mut demoted_direct = Paragraph::with_text("Direct demoted heading", CharProps::default());
  demoted_direct.props = ParaProps {
    style: Some("Heading1".into()),
    outline_level: Some(9),
    ..Default::default()
  };
  let mut demoted_style = Paragraph::with_text("Style-demoted heading", CharProps::default());
  demoted_style.props = ParaProps {
    style: Some("DemotedHeading1".into()),
    ..Default::default()
  };
  let mut derived_title = Paragraph::with_text("Inherited title", CharProps::default());
  derived_title.props = ParaProps {
    style: Some("DerivedDocTitle".into()),
    ..Default::default()
  };
  let mut german_h1 = Paragraph::with_text("Kapitel Eins", CharProps::default());
  german_h1.props = ParaProps {
    style: Some("GermanH1".into()),
    ..Default::default()
  };
  let multiline_cell = Cell {
    blocks: vec![Arc::new(Block::Para(Paragraph::with_text(
      "Line A\nLine B",
      CharProps::default(),
    )))],
    ..Default::default()
  };
  let table = Table {
    rows: vec![Row {
      cells: vec![multiline_cell, Cell::with_text("Col 2")],
      ..Default::default()
    }],
    ..Default::default()
  };
  doc.body = vec![
    Arc::new(Block::Para(demoted_direct)),
    Arc::new(Block::Para(demoted_style)),
    Arc::new(Block::Para(derived_title)),
    Arc::new(Block::Para(german_h1)),
    Arc::new(Block::Table(table)),
  ];

  let parsed = extract_document(&doc, DocumentFormat::Docx).expect("extract");
  let headings: Vec<&str> = parsed
    .chunks
    .iter()
    .filter(|c| c.chunk_type == ChunkType::Heading)
    .map(|c| c.content.as_str())
    .collect();
  assert_eq!(
    headings,
    vec!["# Inherited title", "# Kapitel Eins"],
    "direct and style-level outline_level=9 must demote headings while based_on Title and localized Überschrift 1 promote even when Normal has outline_level=9: {:?}",
    parsed.chunks
  );
  let table_chunk = parsed
    .chunks
    .iter()
    .find(|c| c.chunk_type == ChunkType::Table)
    .expect("table chunk");
  assert!(
    table_chunk.content.contains("| Line A Line B | Col 2 |"),
    "cell newlines must be flattened inside Markdown table row: {}",
    table_chunk.content
  );
}

#[test]
fn textbox_stories_and_footnotes_inside_shapes_are_extracted() {
  let mut doc = Document::new();
  let mut anchor_para = Paragraph::with_text("Body before box.", CharProps::default());
  anchor_para
    .insert_object(
      anchor_para.text.len(),
      craft_wordmodel::InlineObject::Shape {
        kind: craft_wordmodel::para::ShapeKind::TextBox,
        w: 144.0,
        h: 72.0,
        fill: None,
        stroke: None,
        stroke_width: 0.75,
        float: Default::default(),
        story: Some(10),
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
      },
      &CharProps::default(),
    )
    .unwrap();
  anchor_para
    .insert_object(
      anchor_para.text.len(),
      craft_wordmodel::InlineObject::Shape {
        kind: craft_wordmodel::para::ShapeKind::TextBox,
        w: 144.0,
        h: 72.0,
        fill: None,
        stroke: None,
        stroke_width: 0.75,
        float: craft_wordmodel::para::Float {
          hidden: true,
          ..Default::default()
        },
        story: Some(11),
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
      },
      &CharProps::default(),
    )
    .unwrap();
  doc.body = vec![Arc::new(Block::Para(anchor_para))];

  let mut tb_para = Paragraph::with_text("Callout box insight", CharProps::default());
  tb_para
    .insert_object(
      tb_para.text.len(),
      craft_wordmodel::InlineObject::NoteRef {
        id: 20,
        kind: craft_wordmodel::para::NoteKind::Footnote,
        custom: String::new(),
      },
      &CharProps::default(),
    )
    .unwrap();
  doc.parts.insert(
    10,
    Part {
      kind: PartKind::TextBox,
      blocks: vec![Arc::new(Block::Para(tb_para))],
      body: Default::default(),
    },
  );
  doc.parts.insert(
    11,
    Part {
      kind: PartKind::TextBox,
      blocks: vec![Arc::new(Block::Para(Paragraph::with_text(
        "HiddenSelectionPaneTextBox",
        CharProps::default(),
      )))],
      body: Default::default(),
    },
  );
  doc.parts.insert(
    20,
    Part {
      kind: PartKind::Footnote,
      blocks: vec![Arc::new(Block::Para(Paragraph::with_text(
        "TextBox footnote note",
        CharProps::default(),
      )))],
      body: Default::default(),
    },
  );

  let parsed = extract_document(&doc, DocumentFormat::Docx).expect("extract");
  assert!(parsed.text.contains("Callout box insight"), "{}", parsed.text);
  assert!(parsed.text.contains("TextBox footnote note"), "{}", parsed.text);
  assert!(!parsed.text.contains("HiddenSelectionPaneTextBox"), "{}", parsed.text);
}
