// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;
use image::{DynamicImage, ImageFormat};
use std::{io::Cursor, sync::Arc};
use wordcraft_doc::{
  Cell, CharProps, Paragraph, Row, Table,
  numbering::ListKind,
  para_block,
  props::{Border, Borders, NumRef},
};
use yrs::{Doc as YDoc, Map, ReadTxn, Transact, Update, updates::decoder::Decode};

#[test]
fn imported_word_content_is_an_editable_page_with_the_original_title_and_number() {
  let mut document = Document::new();
  document.core.title = "Canonical title".into();
  let mut heading = Paragraph::with_text("Leading heading", CharProps::default()).styled("Heading1");
  heading
    .insert_text(
      heading.text.len(),
      " intact",
      &CharProps {
        bold: Some(true),
        underline: Some(wordcraft_doc::props::Underline::Single),
        ..Default::default()
      },
    )
    .unwrap();
  let num = Arc::make_mut(&mut document.numbering).add_list(ListKind::Numbered);
  Arc::make_mut(&mut document.numbering).abstracts[0].levels[0].start = 4;
  let mut item = Paragraph::with_text("Nested entry", CharProps::default());
  item.props.numbering = Some(NumRef { num, level: 0 });
  document.body = vec![para_block(heading), para_block(item)];
  let bytes = wordcraft_docx::write(&document).expect("write real Word package");
  let imported = prepare_docx(&bytes, "fallback.docx").expect("import Word document");
  assert_eq!(imported.title, "Canonical title");
  let extracted = yjs::extract_text_from_yjs(&imported.snapshot).expect("extract native page");
  assert_eq!(extracted.title.as_deref(), Some("Canonical title"));
  assert!(extracted.markdown.contains("Leading heading"));
  assert!(extracted.markdown.contains("intact"));
  assert!(extracted.markdown.contains("Nested entry"));
  let fragment = crate::doc::document_fragment_from_yjs(&imported.snapshot).expect("native fragment");
  assert!(matches!(
    fragment.blocks.first(),
    Some(crate::doc::DocumentFragmentBlock::Heading { level: 1, .. })
  ));
  assert!(matches!(
    fragment.blocks.get(1),
    Some(crate::doc::DocumentFragmentBlock::ListItem { .. })
  ));
  let ydoc = YDoc::new();
  ydoc
    .transact_mut()
    .apply_update(Update::decode_v1(&imported.snapshot).unwrap())
    .unwrap();
  let txn = ydoc.transact();
  let blocks = txn.get_map("blocks").unwrap();
  assert!(blocks.iter(&txn).any(|(_, block)| match block {
    yrs::Out::YMap(block) => matches!(block.get(&txn, "prop:order"), Some(yrs::Out::Any(yrs::Any::Number(value))) if value.as_f64() == Some(4.0)),
    _ => false,
  }));
  let exported = super::export::encode_test_snapshot(&imported.snapshot, &imported.assets);
  let word = wordcraft_docx::read(&exported.bytes).expect("exported package is readable Word");
  assert_eq!(word.core.title, "Canonical title");
  let Block::Para(heading) = &*word.body[0] else {
    panic!("heading paragraph");
  };
  assert_eq!(word.styles.resolve_para(&heading.props).outline_level, Some(0));
  assert!(
    heading
      .run_ranges()
      .any(|(_, props)| props.bold == Some(true) && props.underline == Some(wordcraft_doc::props::Underline::Single))
  );
  assert_eq!(
    word
      .styles
      .resolve_char(heading.props.style.as_deref(), &CharProps::default())
      .font,
    "Test Heading"
  );
  let Block::Para(item) = &*word.body[1] else {
    panic!("list paragraph");
  };
  let number = word.styles.resolve_para(&item.props).numbering.unwrap();
  let mut counters = Counters::default();
  assert_eq!(
    counters
      .next_label(&word.numbering, number.num, number.level)
      .unwrap()
      .0,
    "4."
  );
}

#[test]
fn empty_or_non_word_input_is_not_a_successful_document() {
  assert!(matches!(
    prepare_docx(b"not a Word document", "wrong.docx"),
    Err(ImportError::Invalid)
  ));
  let blank = wordcraft_docx::write(&Document::new()).expect("write empty Word document");
  assert!(matches!(prepare_docx(&blank, "blank.docx"), Err(ImportError::Empty)));
}

#[test]
fn local_word_notes_keep_rich_bodies_placement_and_repeated_anchor_identity() {
  let mut document = Document::new();
  document.core.title = "Local Word notes".into();
  document.settings.endnote_format = NumFormat::Decimal;
  let mut table = Table::default();
  let mut cell = Cell::empty();
  cell.blocks = vec![para_block(Paragraph::with_text(
    "Note table cell",
    CharProps {
      italic: Some(true),
      ..Default::default()
    },
  ))];
  table.rows.push(Row {
    cells: vec![cell],
    ..Default::default()
  });
  table.grid = vec![200.0];
  let note_list = Arc::make_mut(&mut document.numbering).add_list(ListKind::Bullet);
  let mut first_item = Paragraph::with_text("First note list item", CharProps::default());
  first_item.props.numbering = Some(NumRef {
    num: note_list,
    level: 0,
  });
  let mut second_item = Paragraph::with_text("Second note list item", CharProps::default());
  second_item.props.numbering = Some(NumRef {
    num: note_list,
    level: 0,
  });
  let foot = document.add_part(
    wordcraft_doc::PartKind::Footnote,
    vec![
      para_block(Paragraph::with_text(
        "Rich footnote body",
        CharProps {
          bold: Some(true),
          ..Default::default()
        },
      )),
      Arc::new(Block::Table(table)),
      para_block(first_item),
      para_block(second_item),
    ],
  );
  let end = document.add_part(
    wordcraft_doc::PartKind::Endnote,
    vec![para_block(Paragraph::with_text(
      "Linked endnote body",
      CharProps {
        link: Some("https://example.com/notes".into()),
        ..Default::default()
      },
    ))],
  );
  let hidden = document.add_part(
    wordcraft_doc::PartKind::Footnote,
    vec![para_block(Paragraph::with_text(
      "Hidden note must not reappear",
      CharProps::default(),
    ))],
  );
  let mut paragraph = Paragraph::with_text("Before notes ", CharProps::default());
  for (index, (id, kind)) in [
    (foot, wordcraft_doc::para::NoteKind::Footnote),
    (foot, wordcraft_doc::para::NoteKind::Footnote),
    (end, wordcraft_doc::para::NoteKind::Endnote),
  ]
  .into_iter()
  .enumerate()
  {
    if index == 0 {
      paragraph
        .insert_object(
          paragraph.text.len(),
          InlineObject::BookmarkStart {
            name: "SourceFootnote".into(),
          },
          &CharProps::default(),
        )
        .unwrap();
    }
    paragraph
      .insert_object(
        paragraph.text.len(),
        InlineObject::NoteRef {
          id,
          kind,
          custom: String::new(),
        },
        &CharProps::default(),
      )
      .unwrap();
    if index == 0 {
      paragraph
        .insert_object(
          paragraph.text.len(),
          InlineObject::BookmarkEnd {
            name: "SourceFootnote".into(),
          },
          &CharProps::default(),
        )
        .unwrap();
    }
    if index > 0 {
      paragraph
        .insert_text(paragraph.text.len(), " after ", &CharProps::default())
        .unwrap();
    }
  }
  paragraph
    .insert_object(
      paragraph.text.len(),
      InlineObject::Field {
        instr: "REF SourceFootnote \\h".into(),
        result: "1".into(),
        locked: false,
        dirty: false,
        code: false,
        form: String::new(),
      },
      &CharProps::default(),
    )
    .unwrap();
  paragraph
    .insert_object(
      paragraph.text.len(),
      InlineObject::NoteRef {
        id: hidden,
        kind: wordcraft_doc::para::NoteKind::Footnote,
        custom: String::new(),
      },
      &CharProps {
        hidden: Some(true),
        ..Default::default()
      },
    )
    .unwrap();
  document.body = vec![para_block(paragraph)];
  let imported = prepare_docx(&wordcraft_docx::write(&document).unwrap(), "notes.docx").unwrap();
  let native_notes = |snapshot: &[u8]| {
    let ir =
      crate::doc::content_projection::project_snapshot_for_export(Uuid::new_v4(), Uuid::new_v4(), "Notes", snapshot)
        .unwrap();
    let definitions = ir
      .document
      .blocks
      .iter()
      .filter_map(|block| match block {
        myoxus_public_render::Block::FootnoteDefinition {
          block_id,
          placement,
          number,
          ..
        } => Some((block_id.clone(), (*placement, *number))),
        _ => None,
      })
      .collect::<BTreeMap<_, _>>();
    let references = ir
      .native_text
      .values()
      .flat_map(|block| &block.fields)
      .flat_map(|field| &field.spans)
      .filter_map(|span| {
        Some((
          span.footnote.as_ref()?.definition_id.clone()?,
          span.text.as_ref().map_or(1, |text| text.chars().count()),
        ))
      })
      .fold(BTreeMap::new(), |mut counts, (id, count)| {
        *counts.entry(id).or_insert(0usize) += count;
        counts
      });
    assert_eq!(definitions.len(), 2);
    assert_eq!(references.len(), 2);
    for (id, count) in references {
      let (placement, number) = definitions[&id];
      assert_eq!(number, Some(1));
      assert_eq!(
        count,
        if placement == Some(yjs::footnote::FootnotePlacement::Footnote) {
          3
        } else {
          1
        }
      );
    }
  };
  native_notes(&imported.snapshot);
  let exported = super::export::encode_test_snapshot(&imported.snapshot, &imported.assets);
  assert!(
    !exported
      .warnings
      .iter()
      .any(|warning| warning.code.starts_with("footnote_"))
  );
  let word = wordcraft_docx::read(&exported.bytes).unwrap();
  assert_eq!(word.last_section.endnote_pr.num_fmt, Some(NumFormat::Decimal));
  assert_eq!(
    word
      .parts
      .values()
      .filter(|part| part.kind == wordcraft_doc::PartKind::Footnote)
      .count(),
    1
  );
  assert_eq!(
    word
      .parts
      .values()
      .filter(|part| part.kind == wordcraft_doc::PartKind::Endnote)
      .count(),
    1
  );
  let Block::Para(paragraph) = &*word.body[0] else {
    panic!("Main note anchors")
  };
  let refs = paragraph
    .objects
    .iter()
    .filter_map(|object| match object {
      InlineObject::NoteRef { id, kind, .. } => Some((*id, *kind)),
      _ => None,
    })
    .collect::<Vec<_>>();
  assert_eq!(refs.len(), 2);
  assert_ne!(refs[0], refs[1]);
  assert_eq!(paragraph.objects.iter().filter(|object| matches!(object, InlineObject::Field { instr, result, .. } if instr.starts_with("NOTEREF ") && result == "1")).count(), 2);
  let foot = &word.parts[&refs[0].0];
  let note_lists = foot
    .blocks
    .iter()
    .filter_map(|block| match &**block {
      Block::Para(paragraph) => paragraph.props.numbering,
      _ => None,
    })
    .collect::<Vec<_>>();
  assert_eq!(note_lists.len(), 2);
  assert!(note_lists.iter().all(|number| number.level == 0));
  let Block::Para(body) = &*foot.blocks[0] else {
    panic!("Rich note paragraph")
  };
  assert!(body.text.contains("Rich footnote body"));
  assert!(body.run_ranges().any(|(_, props)| props.bold == Some(true)));
  assert!(foot.blocks.iter().any(|block| matches!(&**block, Block::Table(table) if table.rows[0].cells[0].blocks.iter().any(|block| matches!(&**block, Block::Para(p) if p.text.contains("Note table cell"))))));
  let end = &word.parts[&refs[1].0];
  assert!(end.blocks.iter().any(|block| matches!(&**block, Block::Para(p) if p.run_ranges().any(|(_, props)| props.link.as_deref() == Some("https://example.com/notes")))));
  let again = prepare_docx(&exported.bytes, "again.docx").unwrap();
  native_notes(&again.snapshot);
  assert!(
    !yjs::extract_text_from_yjs(&again.snapshot)
      .unwrap()
      .markdown
      .contains("Hidden note must not reappear")
  );
}

#[test]
fn named_word_styles_and_checkbox_controls_keep_native_body_hierarchy() {
  use myoxus_public_render::{Block as NativeBlock, PublicListKind};
  let mut builder = YjsDocumentBuilder::new("Structured bodies");
  builder.push_list_item(&[YjsTextSegment::plain("Checked task")], false, 0, Some(true));
  builder.push_list_item(&[YjsTextSegment::plain("Nested pending task")], false, 1, Some(false));
  builder.push_list_item(&[YjsTextSegment::plain("Sibling pending task")], false, 0, Some(false));
  let id = builder.push_callout_under("warning", "Warning title", true, true, None);
  let mut rich_body = YjsTextSegment::plain("Rich callout");
  rich_body.bold = true;
  builder.set_container_body(&id, &[rich_body]);
  let context = builder.enter_content_parent(id);
  let mut rich_child = YjsTextSegment::plain("First child");
  rich_child.italic = true;
  builder.push_paragraph(&[rich_child]);
  let code = "let x = 1;\n\tprintln!(\"{x}\");\n";
  builder.push_code("rust", code);
  let code_id = builder.last_created_block_id().unwrap();
  let nested = builder.push_callout_under("note", "", false, true, None);
  builder.set_container_body(&nested, &[YjsTextSegment::plain("Nested note")]);
  let nested_context = builder.enter_content_parent(nested.clone());
  builder.push_paragraph(&[YjsTextSegment::plain("Nested child")]);
  builder.restore_content_parent(nested_context);
  builder.push_table_with_header_rows(&[vec![vec![YjsTextSegment::plain("Cell under callout")]]], 0);
  builder.push_list_item(&[YjsTextSegment::plain("Callout task")], false, 0, Some(false));
  builder.push_paragraph(&[YjsTextSegment::plain("Last child")]);
  builder.restore_content_parent(context);
  builder.push_paragraph(&[YjsTextSegment::plain("After callout")]);
  let source = YDoc::new();
  let snapshot = {
    let mut txn = source.transact_mut();
    txn.apply_update(Update::decode_v1(&builder.encode()).unwrap()).unwrap();
    let blocks = txn.get_map("blocks").unwrap();
    let Some(yrs::Out::YMap(block)) = blocks.get(&txn, &code_id) else {
      panic!("Native code block")
    };
    block.insert(&mut txn, "prop:lineNumber", true);
    let Some(yrs::Out::YMap(block)) = blocks.get(&txn, &nested) else {
      panic!("Nested callout")
    };
    block.insert(
      &mut txn,
      "prop:icon",
      yrs::Any::from_json(r##"{"type":"myoxus-icon","name":"InformationIcon","color":"#000000"}"##).unwrap(),
    );
    txn.encode_state_as_update_v1(&yrs::StateVector::default())
  };
  let exported = super::export::encode_test_snapshot(&snapshot, &[]);
  assert!(
    exported
      .warnings
      .iter()
      .any(|warning| warning.code == "code_language_normalized")
  );
  assert!(
    exported
      .warnings
      .iter()
      .any(|warning| warning.code == "callout_variant_normalized")
  );
  let mut word = wordcraft_docx::read(&exported.bytes).unwrap();
  assert_eq!(
    word.styles.get("Normal").unwrap().para.line_spacing,
    Some(wordcraft_doc::props::LineSpacing::Multiple(1.0)),
    "Callout and prose lines inherit native Word single spacing"
  );
  let paragraphs = word
    .shown_stories()
    .into_iter()
    .flat_map(|story| word.para_paths(story).into_iter().map(move |path| (story, path)))
    .filter_map(|(story, path)| word.para(story, &path))
    .collect::<Vec<_>>();
  assert_eq!(paragraphs.iter().flat_map(|p| &p.objects)
    .filter(|object| matches!(object, InlineObject::ControlStart { control } if matches!(control.kind, wordcraft_doc::ControlKind::CheckBox { .. }))).count(), 4);
  let frame = word
    .body
    .iter()
    .find_map(|block| match &**block {
      Block::Table(t) if t.props.style.as_deref() == Some(CALLOUT_FRAME_STYLE) => Some(t),
      _ => None,
    })
    .expect("Callout layout frame");
  assert_eq!(frame.props.cell_margins, Some([6.0; 4]));
  let Block::Para(header) = &*frame.rows[0].cells[0].blocks[0] else {
    panic!("Callout title")
  };
  assert_eq!(header.props.keep_next, Some(true));
  assert!(
    header
      .runs
      .iter()
      .any(|run| run.props.position.is_some_and(|offset| (-3.0..=-1.0).contains(&offset))),
    "Inline icon ink is lowered to the header ink centre"
  );
  assert!(
    header
      .objects
      .iter()
      .any(|object| matches!(object, InlineObject::Image { .. }))
  );
  assert_eq!(
    word.svg_images.len(),
    2,
    "Emoji and named callout icons both retain SVG with a raster fallback"
  );
  for (raster, svg) in &word.svg_images {
    let bytes = &word.media[raster];
    let image = image::load_from_memory(bytes).unwrap();
    assert_eq!((image.width(), image.height()), (96, 96));
    assert!(std::str::from_utf8(&word.media[svg]).unwrap().starts_with("<svg"));
  }
  let code_lines = paragraphs
    .iter()
    .copied()
    .filter(|p| p.props.style.as_deref() == Some("MyoxusCode"))
    .collect::<Vec<_>>();
  assert!(code_lines.iter().all(|p| p.props.numbering.is_some()));
  assert_eq!(
    code_lines.iter().map(|p| p.final_text()).collect::<Vec<_>>().join("\n"),
    code
  );
  Arc::make_mut(&mut word.styles).styles.push(wordcraft_doc::Style {
    id: "ForeignCode".into(),
    name: "Foreign code style".into(),
    based_on: Some("MyoxusCode".into()),
    ..Default::default()
  });
  word.body.push(para_block(
    Paragraph::with_text("Ordinary custom style", CharProps::default()).styled("ForeignCode"),
  ));
  let imported = prepare_docx(&wordcraft_docx::write(&word).unwrap(), "structured.docx").unwrap();
  assert!(
    !imported
      .warnings
      .iter()
      .any(|warning| warning.code == "checkbox_normalized")
  );
  let ir = crate::doc::content_projection::project_snapshot_for_export(
    Uuid::new_v4(),
    Uuid::new_v4(),
    "Structured bodies",
    &imported.snapshot,
  )
  .unwrap();
  let NativeBlock::List { list, .. } = &ir.document.blocks[0] else {
    panic!("Tasks must stay a native list");
  };
  assert_eq!(list.kind, PublicListKind::Todo);
  assert_eq!(list.items.len(), 2);
  assert_eq!(list.items[0].todo_checked, Some(true));
  assert_eq!(list.items[1].todo_checked, Some(false));
  let NativeBlock::List { list: nested, .. } = &list.items[0].children[0] else {
    panic!("Nested native task");
  };
  assert_eq!(nested.items.len(), 1);
  assert_eq!(nested.items[0].todo_checked, Some(false));
  let NativeBlock::Callout { text, children, .. } = &ir.document.blocks[1] else {
    panic!("Native callout");
  };
  assert!(text.iter().any(|part| part.text == "Rich callout" && part.bold));
  assert!(text.iter().any(|part| part.text == "Warning title" && part.bold));
  assert_eq!(children.len(), 6);
  assert!(
    matches!(&children[0], NativeBlock::Paragraph { text, .. } if text.iter().any(|part| part.text == "First child" && part.italic))
  );
  assert!(matches!(&children[1], NativeBlock::Code { text, .. } if text == code));
  assert!(matches!(&children[2], NativeBlock::Callout { children, .. } if children.len() == 1));
  assert!(matches!(&children[3], NativeBlock::Table { rows, .. } if rows.len() == 1));
  assert!(matches!(&children[4], NativeBlock::List { list, .. } if list.items[0].todo_checked == Some(false)));
  assert!(
    matches!(&children[5], NativeBlock::Paragraph { text, .. } if text.iter().any(|part| part.text == "Last child"))
  );
  assert!(
    matches!(&ir.document.blocks[2], NativeBlock::Paragraph { text, .. } if text.iter().any(|part| part.text == "After callout"))
  );
  assert!(
    matches!(&ir.document.blocks[3], NativeBlock::Paragraph { text, .. } if text.iter().any(|part| part.text == "Ordinary custom style"))
  );
}

#[test]
fn word_math_roundtrip_keeps_structure_placement_and_complete_limit_fallback() {
  use myoxus_public_render::Block as NativeBlock;
  let inline = r"\frac{x^{2}+1}{\sqrt{y}}";
  let display = r"\sum_{i=1}^{n} i=\frac{n(n+1)}{2}";
  let mut builder = YjsDocumentBuilder::new("Equations");
  let mut marker = YjsTextSegment::plain(" ");
  marker.latex = Some(inline.into());
  builder.push_paragraph(&[
    YjsTextSegment::plain("Before "),
    marker.clone(),
    marker,
    YjsTextSegment::plain(" after"),
  ]);
  builder.push_latex_under(display, None);
  let limited = format!("{}tail-not-to-be-truncated", "x".repeat(9000));
  builder.push_latex_under(&limited, None);
  let exported = super::export::encode_test_snapshot(&builder.encode(), &[]);
  assert_eq!(
    exported
      .warnings
      .iter()
      .find(|warning| warning.code == "formula_structure_normalized")
      .unwrap()
      .count,
    1
  );
  let word = wordcraft_docx::read(&exported.bytes).unwrap();
  let equations = word
    .body
    .iter()
    .filter_map(|block| match &**block {
      Block::Para(paragraph) => Some(paragraph),
      _ => None,
    })
    .flat_map(|paragraph| &paragraph.objects)
    .filter_map(|object| match object {
      InlineObject::Equation { math, display, .. } => Some((math, *display)),
      _ => None,
    })
    .collect::<Vec<_>>();
  assert_eq!(equations.len(), 3);
  assert_eq!(
    equations.iter().map(|(_, display)| *display).collect::<Vec<_>>(),
    vec![false, false, true]
  );
  assert_eq!(
    wordcraft_doc::math_latex::to_latex(&equations[0].0.nodes),
    wordcraft_doc::math_latex::to_latex(&math::from_latex(inline).unwrap().nodes)
  );
  let imported = prepare_docx(&exported.bytes, "equations.docx").unwrap();
  let ir = crate::doc::content_projection::project_snapshot_for_export(
    Uuid::new_v4(),
    Uuid::new_v4(),
    "Equations",
    &imported.snapshot,
  )
  .unwrap();
  assert!(
    matches!(&ir.document.blocks[1], NativeBlock::Code { native_latex: true, text, .. } if math::from_latex(text).unwrap().nodes == math::from_latex(display).unwrap().nodes)
  );
  let field = ir
    .native_text
    .values()
    .flat_map(|block| &block.fields)
    .find(|field| field.spans.iter().any(|span| span.latex.is_some()))
    .unwrap();
  assert_eq!(
    field
      .spans
      .iter()
      .filter(|span| span.latex.is_some())
      .map(|span| span.text.as_ref().unwrap().chars().count())
      .sum::<usize>(),
    2
  );
  assert!(field.spans.iter().any(|span| span.text.as_deref() == Some("Before ")));
  assert!(field.spans.iter().any(|span| span.text.as_deref() == Some(" after")));
  assert!(
    yjs::extract_text_from_yjs(&imported.snapshot)
      .unwrap()
      .markdown
      .contains(&limited)
  );
  assert!(math::from_latex(&format!("{}x{}", "\\sqrt{".repeat(30), "}".repeat(30))).is_none());

  // An ordinary Word display object may occur between rich text runs.
  let mut paragraph = Paragraph::with_text(
    "Prefix ",
    CharProps {
      bold: Some(true),
      ..Default::default()
    },
  );
  paragraph
    .insert_object(
      paragraph.text.len(),
      InlineObject::Equation {
        linear: "x^2".into(),
        display: true,
        math: math::from_latex("x^2").unwrap(),
      },
      &CharProps::default(),
    )
    .unwrap();
  paragraph
    .insert_text(paragraph.text.len(), " suffix", &CharProps::default())
    .unwrap();
  let mut document = Document::default();
  document.body = vec![para_block(paragraph)];
  let imported = prepare_docx(&wordcraft_docx::write(&document).unwrap(), "display-between-text.docx").unwrap();
  let ir = crate::doc::content_projection::project_snapshot_for_export(
    Uuid::new_v4(),
    Uuid::new_v4(),
    "Equations",
    &imported.snapshot,
  )
  .unwrap();
  assert!(
    matches!(&ir.document.blocks[0], NativeBlock::Paragraph { text, .. } if text.iter().any(|run| run.text == "Prefix " && run.bold))
  );
  assert!(matches!(
    &ir.document.blocks[1],
    NativeBlock::Code { native_latex: true, .. }
  ));
  assert!(
    matches!(&ir.document.blocks[2], NativeBlock::Paragraph { text, .. } if text.iter().any(|run| run.text == " suffix"))
  );
  let mut formula_only = Paragraph::new();
  formula_only
    .insert_object(
      0,
      InlineObject::Equation {
        linear: "x^2".into(),
        display: false,
        math: math::from_latex("x^2").unwrap(),
      },
      &CharProps::default(),
    )
    .unwrap();
  document.body = vec![para_block(formula_only)];
  assert!(prepare_docx(&wordcraft_docx::write(&document).unwrap(), "formula-only.docx").is_ok());
}

#[test]
fn rich_annotations_and_word_comments_become_ordered_labelled_notes_without_threads() {
  let mut builder = YjsDocumentBuilder::new("Annotation bodies");
  let note = builder.reserve_footnote_definition("existing");
  let mut bold = YjsTextSegment::plain("Complete bold ");
  bold.annotation = Some("same-native-identity".into());
  bold.bold = true;
  let mut italic = YjsTextSegment::plain("and italic linked body");
  italic.annotation = bold.annotation.clone();
  italic.italic = true;
  italic.link = Some("https://example.org/source".into());
  let mut marker = YjsTextSegment::plain(" ");
  marker.footnote = Some(serde_json::json!({"label":"existing","definitionId":note}));
  let mut separated = YjsTextSegment::plain("Separated body");
  separated.annotation = bold.annotation.clone();
  builder.push_paragraph(&[
    YjsTextSegment::plain("Before "),
    bold,
    italic,
    YjsTextSegment::plain(" between "),
    marker.clone(),
    YjsTextSegment::plain(" repeated "),
    marker,
    separated,
    YjsTextSegment::plain(" after"),
  ]);
  builder
    .begin_footnote_body(&note, yjs::footnote::FootnotePlacement::Footnote)
    .unwrap();
  builder.push_paragraph(&[YjsTextSegment::plain("Existing ordinary footnote")]);
  builder.end_footnote_body();
  let exported = super::export::encode_test_snapshot(&builder.encode(), &[]);
  assert_eq!(
    exported
      .warnings
      .iter()
      .find(|warning| warning.code == "annotation_note_normalized")
      .unwrap()
      .count,
    2
  );
  let mut word = wordcraft_docx::read(&exported.bytes).unwrap();
  assert!(word.comments.is_empty());
  let Block::Para(paragraph) = &*word.body[0] else {
    panic!("Main paragraph");
  };
  assert!(!paragraph.final_text().contains("Complete bold"));
  let note_ids = paragraph
    .objects
    .iter()
    .filter_map(|object| match object {
      InlineObject::NoteRef { id, .. } => Some(*id),
      _ => None,
    })
    .collect::<Vec<_>>();
  assert_eq!(note_ids.len(), 3);
  assert!(paragraph.objects.iter().any(
    |object| matches!(object, InlineObject::Field {instr,result,..} if instr.starts_with("NOTEREF ") && result == "2")
  ));
  let body = &word.parts[&note_ids[0]];
  let Block::Para(body) = &*body.blocks[0] else {
    panic!("Rich note body");
  };
  assert_eq!(body.final_text(), "Complete bold and italic linked body");
  assert!(body.runs.iter().any(|run| run.props.bold == Some(true)));
  assert!(
    body
      .runs
      .iter()
      .any(|run| run.props.italic == Some(true) && run.props.link.as_deref() == Some("https://example.org/source"))
  );
  // Comment IDs and part IDs are separate namespaces; never assume equality.
  let part = word.add_part(
    wordcraft_doc::PartKind::Comment,
    vec![para_block(Paragraph::with_text(
      "Rich Word comment",
      CharProps {
        underline: Some(wordcraft_doc::props::Underline::Single),
        ..Default::default()
      },
    ))],
  );
  word.comments.insert(
    901,
    wordcraft_doc::Comment {
      part,
      author: "Historical author, not a user".into(),
      ..Default::default()
    },
  );
  let mut anchor = Paragraph::with_text("Commented text", CharProps::default());
  anchor
    .insert_object(0, InlineObject::CommentStart { id: 901 }, &CharProps::default())
    .unwrap();
  anchor
    .insert_object(
      anchor.text.len(),
      InlineObject::CommentEnd { id: 901 },
      &CharProps::default(),
    )
    .unwrap();
  word.body.push(para_block(anchor));
  let imported = prepare_docx(&wordcraft_docx::write(&word).unwrap(), "notes-and-comment.docx").unwrap();
  assert_eq!(
    imported
      .warnings
      .iter()
      .find(|warning| warning.code == "comment_note_normalized")
      .unwrap()
      .count,
    1
  );
  let ir = crate::doc::content_projection::project_snapshot_for_export(
    Uuid::new_v4(),
    Uuid::new_v4(),
    "Annotation bodies",
    &imported.snapshot,
  )
  .unwrap();
  let definitions = ir
    .native_text
    .values()
    .filter(|block| block.kind == "myoxus:footnote-definition")
    .count();
  assert_eq!(definitions, 4);
  let all = ir
    .native_text
    .values()
    .flat_map(|block| &block.fields)
    .flat_map(|field| &field.spans)
    .collect::<Vec<_>>();
  assert!(
    all
      .iter()
      .any(|span| span.text.as_deref() == Some("Complete bold ") && span.bold)
  );
  assert!(
    all
      .iter()
      .any(|span| span.text.as_deref() == Some("and italic linked body")
        && span.italic
        && span.link.as_deref() == Some("https://example.org/source"))
  );
  assert!(all.iter().any(|span| span.text.as_deref() == Some("[Word comment]")));
  assert!(
    all
      .iter()
      .any(|span| span.text.as_deref() == Some("Rich Word comment") && span.underline)
  );
  assert!(!all.iter().any(|span| {
    span
      .text
      .as_ref()
      .is_some_and(|text| text.contains("Historical author"))
      || span.annotation_id.is_some()
  }));
}

#[test]
fn bookmark_links_bind_new_native_targets_and_reference_labels_require_admission() {
  let mut reference_builder = YjsDocumentBuilder::new("Reference inventory");
  reference_builder.push_bookmark("https://example.org", "Ordinary bookmark");
  let id = reference_builder.last_created_block_id().unwrap();
  let mut snapshot =
    yjs::native_snapshot::document_to_snapshot(&reference_builder.encode(), "source", "Reference inventory").unwrap();
  let block = snapshot["blocks"]
    .as_array_mut()
    .unwrap()
    .iter_mut()
    .find(|block| block["id"] == id)
    .unwrap();
  block["flavour"] = "myoxus:embed-linked-doc".into();
  block["props"] = serde_json::json!({"pageId":"readable","caption":"Authored embed alias"});
  let inventory = block_reference_inventory(&snapshot, Uuid::nil());
  assert!(matches!(&inventory[&id].target,Some(ReferenceTarget::Document{key,..}) if key=="readable"));
  assert_eq!(inventory[&id].alias.as_deref(), Some("Authored embed alias"));
  let mut word = Document::new();
  let mut jump = Paragraph::with_text(
    "Go to target",
    CharProps {
      link: Some("#SectionTarget".into()),
      ..Default::default()
    },
  );
  jump
    .insert_text(
      jump.text.len(),
      " and unresolved",
      &CharProps {
        link: Some("#MissingTarget".into()),
        ..Default::default()
      },
    )
    .unwrap();
  let mut target = Paragraph::with_text("Target heading", CharProps::default()).styled("Heading1");
  target
    .insert_object(
      0,
      InlineObject::BookmarkStart {
        name: "SectionTarget".into(),
      },
      &CharProps::default(),
    )
    .unwrap();
  target
    .insert_object(
      target.text.len(),
      InlineObject::BookmarkEnd {
        name: "SectionTarget".into(),
      },
      &CharProps::default(),
    )
    .unwrap();
  word.body = vec![para_block(jump), para_block(target)];
  let imported = prepare_docx(&wordcraft_docx::write(&word).unwrap(), "bookmarks.docx").unwrap();
  assert_eq!(
    imported
      .warnings
      .iter()
      .find(|warning| warning.code == "bookmark_target_normalized")
      .unwrap()
      .count,
    1
  );
  let ir = crate::doc::content_projection::project_snapshot_for_export(
    Uuid::new_v4(),
    Uuid::new_v4(),
    "Bookmarks",
    &imported.snapshot,
  )
  .unwrap();
  let target_id = ir
    .native_text
    .iter()
    .find(|(_, block)| {
      block.fields.iter().any(|field| {
        field
          .spans
          .iter()
          .any(|span| span.text.as_deref() == Some("Target heading"))
      })
    })
    .unwrap()
    .0;
  assert!(
    ir.native_text
      .values()
      .flat_map(|block| &block.fields)
      .flat_map(|field| &field.spans)
      .any(|span| span.link.as_deref() == Some(format!("?blockIds={target_id}").as_str()))
  );
  let exported = super::export::encode_test_snapshot(&imported.snapshot, &[]);
  let word = wordcraft_docx::read(&exported.bytes).unwrap();
  let Block::Para(jump) = &*word.body[0] else {
    panic!("Jump paragraph");
  };
  let link = jump.runs.iter().find_map(|run| run.props.link.as_deref()).unwrap();
  assert!(word.body.iter().any(|block|matches!(&**block,Block::Para(paragraph) if paragraph.objects.iter().any(|object|matches!(object,InlineObject::BookmarkStart{name} if format!("#{name}")==link)))));

  let mut builder = YjsDocumentBuilder::new("References");
  let mut presentation = ExportReferencePresentation::default();
  let mut spans = vec![YjsTextSegment::plain("Visible ")];
  for block in ["a", "b"] {
    let reference = yjs::MarkdownDocumentReference {
      page_id: "readable".into(),
      title: Some(format!("Alias {block}")),
      description: None,
      params: Some(serde_json::json!({"blockIds":[block]})),
    };
    presentation.documents.insert(
      inline_reference_key(&reference, None),
      ReadableReference {
        label: "Current authorized title".into(),
        url: format!("https://example.org/workspace/ws/readable?blockIds={block}"),
      },
    );
    let mut span = YjsTextSegment::plain(" ");
    span.reference = Some(reference);
    span.bold = true;
    spans.push(span.clone());
    spans.push(span);
  }
  let mut denied = YjsTextSegment::plain(" ");
  denied.reference = Some(yjs::MarkdownDocumentReference {
    page_id: "private-key".into(),
    title: Some("SECRET CACHED TITLE".into()),
    description: None,
    params: None,
  });
  denied.link = Some("https://example.org/SECRET-stale-target-key".into());
  spans.push(denied);
  let mut mention = YjsTextSegment::plain("\u{200b}");
  mention.mention = Some(yjs::NativeMemberMention {
    member: "readable-member".into(),
  });
  spans.push(mention);
  presentation
    .mentions
    .insert("readable-member".into(), "Visible Name".into());
  builder.push_paragraph(&spans);
  let output = super::export::encode_test_snapshot_with_references(&builder.encode(), &[], presentation);
  let word = wordcraft_docx::read(&output.bytes).unwrap();
  let Block::Para(paragraph) = &*word.body[0] else {
    panic!("References paragraph");
  };
  assert!(paragraph.final_text().contains("Alias aAlias aAlias bAlias b"));
  assert!(paragraph.final_text().contains("@Visible Name"));
  assert!(paragraph.final_text().contains("[Unavailable document]"));
  assert!(!paragraph.final_text().contains("SECRET") && !paragraph.final_text().contains("private-key"));
  assert!(
    !paragraph
      .runs
      .iter()
      .any(|run| run.props.link.as_ref().is_some_and(|link| link.contains("SECRET")))
  );
  assert!(paragraph.runs.iter().any(|run| run.props.bold == Some(true)
    && run.props.link.as_deref() == Some("https://example.org/workspace/ws/readable?blockIds=a")));
  assert!(
    paragraph
      .runs
      .iter()
      .any(|run| run.props.link.as_deref() == Some("https://example.org/workspace/ws/readable?blockIds=b"))
  );
}

#[test]
fn real_word_image_bytes_are_preserved_and_inline_order_is_diagnosed() {
  let mut image = Cursor::new(Vec::new());
  DynamicImage::new_rgb8(2, 2)
    .write_to(&mut image, ImageFormat::Png)
    .unwrap();
  let png = image.into_inner();
  let mut document = Document::new();
  document.media.insert("sample.png".into(), Arc::new(png.clone()));
  let mut paragraph = Paragraph::with_text("before after", CharProps::default());
  paragraph
    .insert_object(
      7,
      InlineObject::Image {
        media: "sample.png".into(),
        w: 24.0,
        h: 24.0,
        alt: "sample figure".into(),
        float: Default::default(),
        crop: [0.0; 4],
        fx: Default::default(),
        ole: None,
      },
      &CharProps::default(),
    )
    .unwrap();
  paragraph
    .insert_object(
      paragraph.text.len(),
      InlineObject::Image {
        media: "sample.png".into(),
        w: 24.0,
        h: 24.0,
        alt: "repeated figure".into(),
        float: Default::default(),
        crop: [0.0; 4],
        fx: Default::default(),
        ole: None,
      },
      &CharProps::default(),
    )
    .unwrap();
  document.body = vec![para_block(paragraph)];
  let package = wordcraft_docx::write(&document).unwrap();
  let imported = prepare_docx(&package, "test.docx").unwrap();
  assert_eq!(imported.assets.len(), 1);
  assert_eq!(imported.assets[0].bytes.as_ref(), png);
  assert!(
    imported
      .warnings
      .iter()
      .any(|w| w.code == "inline_image_structure_normalized" && w.count == 1)
  );
  let fragment = crate::doc::document_fragment_from_yjs(&imported.snapshot).unwrap();
  assert!(
    matches!(&fragment.blocks[0], crate::doc::DocumentFragmentBlock::Paragraph { text, .. } if text.iter().any(|s| s.text.contains("before")))
  );
  assert!(matches!(
    &fragment.blocks[1],
    crate::doc::DocumentFragmentBlock::Image { .. }
  ));
  assert!(
    matches!(&fragment.blocks[2], crate::doc::DocumentFragmentBlock::Paragraph { text, .. } if text.iter().any(|s| s.text.contains("after")))
  );
  assert!(matches!(
    &fragment.blocks[3],
    crate::doc::DocumentFragmentBlock::Image { .. }
  ));
  let exported = super::export::encode_test_snapshot(&imported.snapshot, &imported.assets);
  let word = wordcraft_docx::read(&exported.bytes).expect("exported figures");
  assert_eq!(word.media.len(), 1, "repeated figures reuse media bytes");
  assert!(word.media.values().any(|bytes| bytes.as_ref() == &png));

  // Native table cells only hold attributed text: keep a labelled position
  // in the cell and materialize the binary as an adjacent editable figure.
  let mut table_document = Document::new();
  table_document.media.insert("sample.png".into(), Arc::new(png.clone()));
  let mut cell_text = Paragraph::with_text("label ", CharProps::default());
  cell_text
    .insert_object(
      cell_text.text.len(),
      InlineObject::Image {
        media: "sample.png".into(),
        w: 24.0,
        h: 24.0,
        alt: "cell figure".into(),
        float: Default::default(),
        crop: [0.0; 4],
        fx: Default::default(),
        ole: None,
      },
      &CharProps::default(),
    )
    .unwrap();
  let mut cell = Cell::empty();
  cell.blocks = vec![para_block(cell_text)];
  table_document.body = vec![Arc::new(Block::Table(Table {
    rows: vec![Row {
      cells: vec![cell],
      ..Default::default()
    }],
    ..Default::default()
  }))];
  let table_bytes = wordcraft_docx::write(&table_document).unwrap();
  let table_import = prepare_docx(&table_bytes, "table-image.docx").unwrap();
  assert_eq!(table_import.assets.len(), 1);
  assert_eq!(table_import.assets[0].bytes.as_ref(), png);
  assert!(
    table_import
      .warnings
      .iter()
      .any(|warning| warning.code == "table_image_structure_normalized")
  );
  let table_fragment = crate::doc::document_fragment_from_yjs(&table_import.snapshot).unwrap();
  assert!(
    matches!(&table_fragment.blocks[0], crate::doc::DocumentFragmentBlock::Table { rows, .. }
    if rows[0][0].iter().any(|segment| segment.text.contains("cell figure")))
  );
  assert!(matches!(
    &table_fragment.blocks[1],
    crate::doc::DocumentFragmentBlock::Image { .. }
  ));
}

#[test]
fn word_merged_columns_keep_following_cells_in_their_original_grid_positions() {
  let mut document = Document::new();
  let mut merged = Cell::with_text("wide");
  merged.props.span = 2;
  let mut tall_start = Cell::with_text("tall");
  tall_start.props.vmerge = wordcraft_doc::props::VMerge::Restart;
  let mut tall_cont = Cell::empty();
  tall_cont.props.vmerge = wordcraft_doc::props::VMerge::Continue;
  let table = Table {
    grid: vec![80.0; 3],
    rows: vec![
      Row {
        props: wordcraft_doc::props::RowProps {
          header: true,
          ..Default::default()
        },
        cells: vec![Cell::with_text("one"), Cell::with_text("two"), Cell::with_text("three")],
        ..Default::default()
      },
      Row {
        cells: vec![merged, tall_start],
        ..Default::default()
      },
      Row {
        cells: vec![Cell::with_text("b1"), Cell::with_text("b2"), tall_cont],
        ..Default::default()
      },
    ],
    ..Default::default()
  };
  document.body = vec![std::sync::Arc::new(Block::Table(table))];
  let bytes = wordcraft_docx::write(&document).expect("write table package");
  let imported = prepare_docx(&bytes, "table.docx").expect("read table package");
  assert!(
    !imported
      .warnings
      .iter()
      .any(|warning| warning.code == "merged_cells_normalized"),
    "clean rectangular gridSpan/vMerge must preserve natively without warning: {:?}",
    imported.warnings
  );
  let fragment = crate::doc::document_fragment_from_yjs(&imported.snapshot).unwrap();
  let crate::doc::DocumentFragmentBlock::Table { rows, cell_spans, .. } = &fragment.blocks[0] else {
    panic!("native editable table")
  };
  assert_eq!(rows.len(), 3);
  assert_eq!(rows[1].len(), 3);
  assert!(rows[1][0].iter().any(|segment| segment.text == "wide"));
  assert!(rows[1][1].is_empty());
  assert!(rows[1][2].iter().any(|segment| segment.text == "tall"));
  assert_eq!(
    cell_spans,
    &vec![
      yjs::TableCellSpan {
        row: 1,
        column: 0,
        colspan: 2,
        rowspan: 1
      },
      yjs::TableCellSpan {
        row: 1,
        column: 2,
        colspan: 1,
        rowspan: 2
      },
    ]
  );
  // DOCX export roundtrip preserves gridSpan + VMerge::Restart/Continue.
  let exported = super::export::encode_test_snapshot(&imported.snapshot, &imported.assets);
  let word = wordcraft_docx::read(&exported.bytes).unwrap();
  let Block::Table(table) = &*word.body[0] else {
    panic!("Word table, not a text placeholder");
  };
  assert!(table.rows[0].props.header);
  assert_eq!(table.rows[1].cells.len(), 2);
  assert_eq!(table.rows[1].cells[0].span(), 2);
  assert_eq!(
    table.rows[1].cells[1].props.vmerge,
    wordcraft_doc::props::VMerge::Restart
  );
  assert_eq!(table.rows[2].cells.len(), 3);
  assert_eq!(
    table.rows[2].cells[2].props.vmerge,
    wordcraft_doc::props::VMerge::Continue
  );

  // ODT export -> import roundtrip preserves identical native spans.
  let shared = wordcraft_docx::to_shared_model(&word).expect("convert merged doc to shared model");
  let odt_bytes = craft_odf::text::export(&shared).expect("export merged ODT");
  let odt_imp = prepare_office_with_visuals(&odt_bytes, "merged.odt", None, None).expect("import merged ODT");
  let odt_frag = crate::doc::document_fragment_from_yjs(&odt_imp.snapshot).unwrap();
  let crate::doc::DocumentFragmentBlock::Table {
    cell_spans: odt_spans, ..
  } = &odt_frag.blocks[0]
  else {
    panic!("native ODT table");
  };
  assert_eq!(odt_spans, cell_spans);
}

#[test]
fn bordered_word_rule_becomes_a_visible_native_divider() {
  let mut document = Document::new();
  let mut rule = Paragraph::new();
  rule.props.borders = Some(Borders {
    bottom: Some(Border::single(1.0)),
    ..Default::default()
  });
  document.body = vec![para_block(rule)];
  let bytes = wordcraft_docx::write(&document).unwrap();
  let imported = prepare_docx(&bytes, "divider.docx").expect("line is usable document content");
  assert!(
    imported
      .warnings
      .iter()
      .any(|warning| warning.code == "border_divider_normalized")
  );
  let fragment = crate::doc::document_fragment_from_yjs(&imported.snapshot).unwrap();
  assert!(matches!(fragment.blocks[0], crate::doc::DocumentFragmentBlock::Divider));
}

#[test]
fn docx_import_prefers_paired_svg_strips_hostile_refs_and_roundtrips_with_svg_blip() {
  let visuals = super::vector_media::tests::test_preview_visuals();
  let mut png_buf = std::io::Cursor::new(Vec::new());
  image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 80, 160, 255])))
    .write_to(&mut png_buf, image::ImageFormat::Png)
    .unwrap();
  let png = png_buf.into_inner();

  let temp = tempfile::Builder::new()
    .prefix("myoxus-docx-svg-exfil-")
    .tempdir_in(".")
    .unwrap();
  let secret = temp.path().join("local-secret.png");
  std::fs::write(&secret, &png).unwrap();
  let hostile_svg = format!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><script>alert(1)</script><rect width="80" height="40" fill="#225588" onclick="alert(2)"/><image href="{}" width="10" height="10"/></svg>"##,
    secret.canonicalize().unwrap().display()
  );

  let mut document = Document::new();
  let raster_key = document.add_media(png, "png");
  let svg_key = document.add_media(hostile_svg.into_bytes(), "svg");
  let paired_key = document.pair_svg(raster_key, svg_key);
  let mut para = Paragraph::new();
  para
    .insert_object(
      0,
      InlineObject::Image {
        media: paired_key,
        w: 80.0,
        h: 40.0,
        alt: "Company logo".into(),
        float: Default::default(),
        crop: [0.0; 4],
        fx: Default::default(),
        ole: None,
      },
      &wordcraft_doc::CharProps::default(),
    )
    .unwrap();
  document.body = vec![para_block(para)];
  let bytes = wordcraft_docx::write(&document).unwrap();

  let imported = prepare_docx_with_visuals(&bytes, "logo.docx", Some(&visuals)).unwrap();
  assert_eq!(imported.assets.len(), 1);
  assert_eq!(imported.assets[0].mime, "image/svg+xml");
  assert!(imported.assets[0].key.ends_with(".svg"));
  let stored_svg = std::str::from_utf8(&imported.assets[0].bytes).unwrap();
  assert!(stored_svg.contains("<path"), "vector geometry preserved: {stored_svg}");
  assert!(!stored_svg.contains("<script") && !stored_svg.contains("onclick"));
  assert!(
    !stored_svg.contains("<image"),
    "local href must be blocked: {stored_svg}"
  );

  // Export back to DOCX with visuals and verify valid OOXML + retained asvg:svgBlip.
  let exported = super::export::encode_test_snapshot_with_visuals(&imported.snapshot, &imported.assets, visuals);
  super::export::assert_valid_docx_package(&exported.bytes);
  let roundtripped = wordcraft_docx::read(&exported.bytes).unwrap();
  assert_eq!(
    roundtripped.svg_images.len(),
    1,
    "exported DOCX must retain asvg:svgBlip"
  );
}

#[test]
fn docx_import_converts_emf_vectors_to_svg_unwraps_bitmap_wmf_and_accepts_extended_rasters() {
  let visuals = super::vector_media::tests::test_preview_visuals();
  let mut document = Document::new();
  let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 4, image::Rgba([40, 120, 60, 255])));

  let add_image_para = |doc: &mut Document, bytes: Vec<u8>, ext: &str, alt: &str| {
    let media = doc.add_media(bytes, ext);
    let mut para = Paragraph::new();
    para
      .insert_object(
        0,
        InlineObject::Image {
          media,
          w: 60.0,
          h: 30.0,
          alt: alt.into(),
          float: Default::default(),
          crop: [0.0; 4],
          fx: Default::default(),
          ole: None,
        },
        &wordcraft_doc::CharProps::default(),
      )
      .unwrap();
    doc.body.push(para_block(para));
  };

  document.body.clear();
  add_image_para(
    &mut document,
    super::vector_media::tests::sample_emf_vector_with_text_and_clip(),
    "emf",
    "EMF vector",
  );
  add_image_para(
    &mut document,
    super::vector_media::tests::sample_wmf_single_bitmap(),
    "wmf",
    "WMF bitmap",
  );
  for (fmt, ext, alt) in [
    (image::ImageFormat::WebP, "webp", "WebP raster"),
    (image::ImageFormat::Gif, "gif", "GIF raster"),
    (image::ImageFormat::Bmp, "bmp", "BMP raster"),
    (image::ImageFormat::Tiff, "tiff", "TIFF raster"),
  ] {
    let mut buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut buf, fmt).unwrap();
    add_image_para(&mut document, buf.into_inner(), ext, alt);
  }

  let bytes = wordcraft_docx::write(&document).unwrap();
  let imported = prepare_docx_with_visuals(&bytes, "mixed-media.docx", Some(&visuals)).unwrap();

  assert!(
    imported
      .assets
      .iter()
      .any(|a| a.mime == "image/svg+xml" && std::str::from_utf8(&a.bytes).unwrap().contains("<path")),
    "EMF vector must be stored as sanitized SVG with vector <path>"
  );
  assert!(imported.assets.iter().any(|a| a.mime == "image/webp"));
  assert!(imported.assets.iter().any(|a| a.mime == "image/gif"));
  assert!(imported.assets.iter().any(|a| a.mime == "image/png"));
  assert!(
    imported
      .warnings
      .iter()
      .any(|w| w.code == "metafile_raster_unwrapped_normalized"),
    "single-bitmap WMF must emit metafile_raster_unwrapped_normalized"
  );
  assert!(
    !imported
      .warnings
      .iter()
      .any(|w| w.code == "unsupported_image_omitted" || w.code == "unreadable_image_omitted"),
    "all vector and extended raster media must import cleanly: {:?}",
    imported.warnings
  );
}

#[test]
fn prepare_office_blocks_strips_page_shells_and_partitions_footnotes() {
  let mut document = Document::new();
  let mut body = Paragraph::with_text("Main body with footnote", wordcraft_doc::CharProps::default());
  let note_id = 1u32;
  body
    .insert_object(
      body.text.len(),
      InlineObject::NoteRef {
        id: note_id,
        kind: wordcraft_doc::para::NoteKind::Footnote,
        custom: String::new(),
      },
      &wordcraft_doc::CharProps::default(),
    )
    .unwrap();
  document.body = vec![para_block(body)];
  document.parts.insert(
    note_id,
    wordcraft_doc::Part {
      kind: wordcraft_doc::PartKind::Footnote,
      blocks: vec![para_block(Paragraph::with_text(
        "Footnote body text",
        wordcraft_doc::CharProps::default(),
      ))],
      body: Default::default(),
    },
  );
  let bytes = wordcraft_docx::write(&document).unwrap();
  let prepared = prepare_office_blocks(&bytes, "notes.docx", None).unwrap();
  assert!(!prepared.content_root_ids.is_empty());
  assert_eq!(prepared.footnote_definition_ids.len(), 1);
  assert!(
    prepared
      .blocks
      .iter()
      .all(|b| !matches!(b.flavour.as_str(), "myoxus:page" | "myoxus:surface" | "myoxus:note")),
    "wrapper shells must be omitted from extracted office blocks"
  );
  assert!(
    prepared
      .blocks
      .iter()
      .any(|b| b.id == prepared.footnote_definition_ids[0] && b.flavour == "myoxus:footnote-definition")
  );
}

fn snapshot_plain_text(prepared: &PreparedDocx) -> String {
  let ir = crate::doc::content_projection::project_snapshot_for_export(
    Uuid::nil(),
    Uuid::nil(),
    &prepared.title,
    &prepared.snapshot,
  )
  .expect("project snapshot");
  serde_json::to_string(&ir).expect("serialize ir")
}

fn encrypt_doc_xor_fixture(plain_doc_bytes: &[u8], pw: &[u8]) -> Vec<u8> {
  const PAD_ARRAY: [u8; 15] = [
    0xBB, 0xFF, 0xFF, 0xBA, 0xFF, 0xFF, 0xB9, 0x80, 0x00, 0xBE, 0x0F, 0x00, 0xBF, 0x0F, 0x00,
  ];
  const INITIAL_CODE: [u16; 15] = [
    0xE1F0, 0x1D0F, 0xCC9C, 0x84C0, 0x110C, 0x0E10, 0xF1CE, 0x313E, 0x1872, 0xE139, 0xD40F, 0x84F9, 0x280C, 0xA96A,
    0x4EC3,
  ];
  const XOR_MATRIX: [u16; 105] = [
    0xAEFC, 0x4DD9, 0x9BB2, 0x2745, 0x4E8A, 0x9D14, 0x2A09, 0x7B61, 0xF6C2, 0xFDA5, 0xEB6B, 0xC6F7, 0x9DCF, 0x2BBF,
    0x4563, 0x8AC6, 0x05AD, 0x0B5A, 0x16B4, 0x2D68, 0x5AD0, 0x0375, 0x06EA, 0x0DD4, 0x1BA8, 0x3750, 0x6EA0, 0xDD40,
    0xD849, 0xA0B3, 0x5147, 0xA28E, 0x553D, 0xAA7A, 0x44D5, 0x6F45, 0xDE8A, 0xAD35, 0x4A4B, 0x9496, 0x390D, 0x721A,
    0xEB23, 0xC667, 0x9CEF, 0x29FF, 0x53FE, 0xA7FC, 0x5FD9, 0x47D3, 0x8FA6, 0x0F6D, 0x1EDA, 0x3DB4, 0x7B68, 0xF6D0,
    0xB861, 0x60E3, 0xC1C6, 0x93AD, 0x377B, 0x6EF6, 0xDDEC, 0x45A0, 0x8B40, 0x06A1, 0x0D42, 0x1A84, 0x3508, 0x6A10,
    0xAA51, 0x4483, 0x8906, 0x022D, 0x045A, 0x08B4, 0x1168, 0x76B4, 0xED68, 0xCAF1, 0x85C3, 0x1BA7, 0x374E, 0x6E9C,
    0x3730, 0x6E60, 0xDCC0, 0xA9A1, 0x4363, 0x86C6, 0x1DAD, 0x3331, 0x6662, 0xCCC4, 0x89A9, 0x0373, 0x06E6, 0x0DCC,
    0x1021, 0x2042, 0x4084, 0x8108, 0x1231, 0x2462, 0x48C4,
  ];
  let mut key = INITIAL_CODE[pw.len() - 1];
  let mut current = 0x68i32;
  for &ch_in in pw.iter().rev() {
    let mut ch = ch_in;
    for _ in 0..7 {
      if ch & 0x40 != 0 {
        key ^= XOR_MATRIX[current as usize];
      }
      ch <<= 1;
      current -= 1;
    }
  }
  let mut verifier = 0u16;
  for &b in pw.iter().rev().chain(std::iter::once(&(pw.len() as u8))) {
    let i1 = u16::from(verifier & 0x4000 != 0);
    let i2 = verifier.wrapping_mul(2) & 0x7FFF;
    verifier = (i1 | i2) ^ u16::from(b);
  }
  verifier ^= 0xCE4B;
  let lkey = (u32::from(key) << 16) | u32::from(verifier);
  let (high, low) = ((key >> 8) as u8, key as u8);
  let mut arr = [0u8; 16];
  for (i, slot) in arr.iter_mut().enumerate() {
    *slot = pw
      .get(i)
      .copied()
      .unwrap_or_else(|| PAD_ARRAY.get(i.saturating_sub(pw.len())).copied().unwrap_or(0));
  }
  let (pairs, _) = arr.as_chunks_mut::<2>();
  for pair in pairs {
    pair[0] = (pair[0] ^ low).rotate_right(1);
    pair[1] = (pair[1] ^ high).rotate_right(1);
  }
  let comp = craft_cfb::CompoundFile::open(plain_doc_bytes).expect("open plain .doc CFB");
  let mut word = comp
    .read_path_capped("WordDocument", 1024 * 1024)
    .expect("WordDocument");
  let flags = u16::from_le_bytes([word[0x0A], word[0x0B]]) | 0x0100 | 0x8000;
  let table_name = if flags & 0x0200 != 0 { "1Table" } else { "0Table" };
  let mut table = comp.read_path_capped(table_name, 1024 * 1024).expect("table stream");
  word[0x0A..0x0C].copy_from_slice(&flags.to_le_bytes());
  word[0x0E..0x12].copy_from_slice(&lkey.to_le_bytes());
  for (data, skip) in [(&mut word, 68usize), (&mut table, 0usize)] {
    for (i, b) in data.iter_mut().enumerate().skip(skip) {
      if *b != 0 && *b ^ arr[i % 16] != 0 {
        *b ^= arr[i % 16];
      }
    }
  }
  let mut streams: Vec<(&str, Vec<u8>)> = vec![("WordDocument", word), (table_name, table)];
  if let Ok(mut data_stream) = comp.read_path_capped("Data", 1024 * 1024) {
    for (i, b) in data_stream.iter_mut().enumerate() {
      if *b != 0 && *b ^ arr[i % 16] != 0 {
        *b ^= arr[i % 16];
      }
    }
    streams.push(("Data", data_stream));
  }
  let refs: Vec<(&str, &[u8])> = streams.iter().map(|(n, d)| (*n, d.as_slice())).collect();
  craft_cfb::write_streams(craft_cfb::Version::V3, &refs).expect("write encrypted CFB")
}

#[test]
fn multi_format_office_import_supports_doc_odt_fodt_rtf_and_vector_first_odt_svg() {
  // 1. `.doc` (Word 97-2003 binary)
  let mut doc_model = craft_wordmodel::Document::new();
  doc_model.core.title = "Legacy Binary Report".into();
  doc_model.body = vec![
    craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
      "Quarterly binary summary",
      craft_wordmodel::CharProps::default(),
    ))
    .into(),
    craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
      "Second paragraph in legacy Word format.",
      craft_wordmodel::CharProps::default(),
    ))
    .into(),
  ];
  let doc_bytes = craft_doc_binary::write(&doc_model).expect("write .doc");
  let doc_prepared = prepare_office_with_visuals(&doc_bytes, "legacy.doc", None, None).expect("import .doc");
  assert_eq!(doc_prepared.title, "Legacy Binary Report");
  assert!(snapshot_plain_text(&doc_prepared).contains("Quarterly binary summary"));

  // 2. `.odt` and `.fodt` via craft-odf
  let odt_bytes = craft_odf::text::export(&doc_model).expect("export .odt");
  let odt_prepared = prepare_office_with_visuals(&odt_bytes, "report.odt", None, None).expect("import .odt");
  assert!(snapshot_plain_text(&odt_prepared).contains("Quarterly binary summary"));

  let fodt_xml = craft_odf::text::export_flat(&doc_model).expect("export .fodt");
  let fodt_prepared = prepare_office_with_visuals(&fodt_xml, "report.fodt", None, None).expect("import .fodt");
  assert!(snapshot_plain_text(&fodt_prepared).contains("Second paragraph in legacy Word format."));

  // 3. `.odt` with LibreOffice-style <draw:frame> containing SVG + PNG fallback: SVG MUST win!
  let mut png_buf = std::io::Cursor::new(Vec::new());
  image::RgbImage::from_pixel(4, 4, image::Rgb([10, 20, 30]))
    .write_to(&mut png_buf, image::ImageFormat::Png)
    .unwrap();
  let png_bytes = png_buf.into_inner();
  let hostile_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="40" viewBox="0 0 60 40"><script>alert(1)</script><rect x="2" y="2" width="56" height="36" fill="#2563eb"/></svg>"##;
  let content_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"
xmlns:xlink="http://www.w3.org/1999/xlink" office:version="1.3">
<office:body><office:text>
  <text:p>Vector figure: <draw:frame draw:name="Chart" text:anchor-type="as-char" svg:width="1in" svg:height="0.75in"><draw:image xlink:href="Pictures/vector.svg" xlink:type="simple"/><draw:image xlink:href="Pictures/fallback.png" xlink:type="simple"/></draw:frame></text:p>
</office:text></office:body>
</office:document-content>"#;
  let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3">
<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>
<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
<manifest:file-entry manifest:full-path="Pictures/vector.svg" manifest:media-type="image/svg+xml"/>
<manifest:file-entry manifest:full-path="Pictures/fallback.png" manifest:media-type="image/png"/>
</manifest:manifest>"#;
  let mut odt_svg_cursor = std::io::Cursor::new(Vec::new());
  {
    let mut zw = zip::ZipWriter::new(&mut odt_svg_cursor);
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zw.start_file("mimetype", stored).unwrap();
    std::io::Write::write_all(&mut zw, b"application/vnd.oasis.opendocument.text").unwrap();
    zw.start_file("META-INF/manifest.xml", deflated).unwrap();
    std::io::Write::write_all(&mut zw, manifest_xml.as_bytes()).unwrap();
    zw.start_file("content.xml", deflated).unwrap();
    std::io::Write::write_all(&mut zw, content_xml.as_bytes()).unwrap();
    zw.start_file("Pictures/vector.svg", deflated).unwrap();
    std::io::Write::write_all(&mut zw, hostile_svg).unwrap();
    zw.start_file("Pictures/fallback.png", deflated).unwrap();
    std::io::Write::write_all(&mut zw, &png_bytes).unwrap();
    zw.finish().unwrap();
  }
  let odt_svg_prepared =
    prepare_office_with_visuals(&odt_svg_cursor.into_inner(), "diagram.odt", None, None).expect("import SVG ODT");
  assert_eq!(odt_svg_prepared.assets.len(), 1);
  assert_eq!(
    odt_svg_prepared.assets[0].mime, "image/svg+xml",
    "ODT <draw:frame> must preserve vector SVG over PNG fallback"
  );
  let sanitized_svg = std::str::from_utf8(&odt_svg_prepared.assets[0].bytes).unwrap();
  assert!(!sanitized_svg.contains("<script"));
  assert!(sanitized_svg.contains("<svg"));

  // 4. `.rtf` with non-ASCII codepage/Unicode + table + picture
  let png_hex: String = png_bytes.iter().map(|b| format!("{b:02x}")).collect();
  let rtf_payload = format!(
    r"{{\rtf1\ansi\ansicpg1252\deff0{{\fonttbl{{\f0 Helvetica;}}}}\pard Caf\'e9 \u8364?5\par\trowd\cellx2000\cellx4000\intbl Cell A\cell Cell B\cell\row\pard {{\pict\pngblip\picw4\pich4\picwgoal300\pichgoal300 {png_hex}}}\par}}"
  );
  let rtf_prepared = prepare_office_with_visuals(rtf_payload.as_bytes(), "memo.rtf", None, None).expect("import .rtf");
  let rtf_text = snapshot_plain_text(&rtf_prepared);
  assert!(rtf_text.contains("Café €5"), "RTF Unicode/codepage text: {rtf_text}");
  assert!(rtf_text.contains("Cell A") && rtf_text.contains("Cell B"));
  assert!(
    rtf_prepared.assets.iter().any(|a| a.mime == "image/png"),
    "RTF embedded picture must be extracted"
  );

  // 5. Fail-closed magic-byte / extension mismatch rejection
  assert!(matches!(
    prepare_office_with_visuals(rtf_payload.as_bytes(), "spoofed.docx", None, None),
    Err(ImportError::Invalid)
  ));
  assert!(matches!(
    prepare_office_with_visuals(b"not an office file", "fake.doc", None, None),
    Err(ImportError::Invalid)
  ));

  // 6. Fail-closed rejection of non-Word OOXML (.xlsx), ODF without mimetype (.ods),
  //    spaced non-text Flat ODF (.fods), and non-Word OLE CFB containers.
  let make_zip = |entries: &[(&str, &[u8])]| -> Vec<u8> {
    use std::io::Write as _;
    let mut buf = std::io::Cursor::new(Vec::new());
    {
      let mut w = zip::ZipWriter::new(&mut buf);
      for (name, bytes) in entries {
        w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(bytes).unwrap();
      }
      w.finish().unwrap();
    }
    buf.into_inner()
  };
  let xlsx = make_zip(&[
    ("[Content_Types].xml", b"<Types/>"),
    ("xl/workbook.xml", b"<workbook/>"),
  ]);
  assert_eq!(OfficeImportFormat::detect(&xlsx, "book"), None);
  assert_eq!(OfficeImportFormat::detect(&xlsx, "book.docx"), None);

  let ods_no_mime = make_zip(&[
    (
      "META-INF/manifest.xml",
      br#"<manifest:manifest><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="Object 1/" manifest:media-type="application/vnd.oasis.opendocument.text"/></manifest:manifest>"#,
    ),
    ("content.xml", b"<office:document-content/>"),
  ]);
  assert_eq!(OfficeImportFormat::detect(&ods_no_mime, "sheet"), None);
  assert_eq!(OfficeImportFormat::detect(&ods_no_mime, "sheet.odt"), None);

  // Case-insensitive OPC `Word/document.xml` and non-default main part in `[Content_Types].xml` are recognized as DOCX.
  let mixed_case_docx = make_zip(&[("Word/document.xml", b"<w:document/>")]);
  assert_eq!(
    OfficeImportFormat::detect(&mixed_case_docx, "case.docx"),
    Some(OfficeImportFormat::Docx)
  );
  let custom_main_docx = make_zip(&[
    (
      "[Content_Types].xml",
      br#"<Types><Override PartName="/word/document2.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
    ),
    ("word/document2.xml", b"<w:document/>"),
  ]);
  assert_eq!(
    OfficeImportFormat::detect(&custom_main_docx, "custom.docx"),
    Some(OfficeImportFormat::Docx)
  );

  // Encrypted ODT without `mimetype` whose `/` manifest entry appears past byte 8192 is still recognized.
  let mut long_manifest =
    String::from(r#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">"#);
  for idx in 0..120 {
    long_manifest.push_str(&format!(
      r#"<manifest:file-entry manifest:full-path="Pictures/asset-{idx:04}.png" manifest:media-type="image/png"/>"#
    ));
  }
  long_manifest.push_str(
    r#"<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/></manifest:manifest>"#,
  );
  assert!(long_manifest.len() > 8192);
  let long_odt = make_zip(&[("META-INF/manifest.xml", long_manifest.as_bytes())]);
  assert_eq!(
    OfficeImportFormat::detect(&long_odt, "encrypted.odt"),
    Some(OfficeImportFormat::Odt)
  );

  let fods_spaced = br#"<office:document office:mimetype = "application/vnd.oasis.opendocument.spreadsheet"><office:body/></office:document>"#;
  assert_eq!(OfficeImportFormat::detect(fods_spaced, "sheet.fodt"), None);
  assert_eq!(
    OfficeImportFormat::detect(br#"<office:document><office:body/></office:document>"#, "raw.fodt"),
    None
  );
  // Quote-safe, attribute-boundary-checked `.fodt` detection: reject prefixed/embedded spoof
  // while accepting valid `.fodt` with `office:mimetype` after quoted `>` or `xmlns` containing it.
  let fods_spoof = br#"<office:document data-office:mimetype="application/vnd.oasis.opendocument.text" office:mimetype="application/vnd.oasis.opendocument.spreadsheet"><office:body/></office:document>"#;
  assert_eq!(OfficeImportFormat::detect(fods_spoof, "spoof"), None);
  let fodt_quoted_gt = br#"<office:document xmlns:x="urn:office:mimetype" x:note="a>b" office:mimetype="application/vnd.oasis.opendocument.text"><office:body/></office:document>"#;
  assert_eq!(
    OfficeImportFormat::detect(fodt_quoted_gt, "valid.fodt"),
    Some(OfficeImportFormat::Fodt)
  );

  // UTF-16LE `[Content_Types].xml` with non-default main part is still detected as DOCX.
  let utf16_ct_str = r#"<?xml version="1.0" encoding="UTF-16"?><Types><Override PartName="/word/main.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
  let mut utf16_ct = vec![0xFFu8, 0xFEu8];
  for unit in utf16_ct_str.encode_utf16() {
    utf16_ct.extend_from_slice(&unit.to_le_bytes());
  }
  let utf16_docx = make_zip(&[
    ("[Content_Types].xml", utf16_ct.as_slice()),
    ("word/main.xml", b"<w:document/>"),
  ]);
  assert_eq!(
    OfficeImportFormat::detect(&utf16_docx, "utf16.docx"),
    Some(OfficeImportFormat::Docx)
  );

  // Hidden runs (`w:vanish`) in secondary stories (Header/Footer/TextBox) must not leak on import.
  let mut sec_doc = craft_wordmodel::Document::new();
  sec_doc.body = vec![
    craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
      "Visible body",
      craft_wordmodel::CharProps::default(),
    ))
    .into(),
  ];
  let mut hdr_para = craft_wordmodel::Paragraph::with_text("VisibleHeader ", craft_wordmodel::CharProps::default());
  hdr_para.text.push_str("VanishedHeaderSecret");
  hdr_para.runs.push(craft_wordmodel::para::Run {
    len: "VanishedHeaderSecret".len(),
    props: craft_wordmodel::CharProps {
      hidden: Some(true),
      ..Default::default()
    },
  });
  sec_doc.parts.insert(
    1,
    craft_wordmodel::Part {
      kind: craft_wordmodel::PartKind::Header,
      blocks: vec![craft_wordmodel::Block::Para(hdr_para).into()],
      body: Default::default(),
    },
  );
  sec_doc.last_section.headers.default = Some(1);
  let sec_docx_bytes = wordcraft_docx::write(&wordcraft_docx::from_shared_model(sec_doc).unwrap()).unwrap();
  let prepared_sec = prepare_office_with_visuals(&sec_docx_bytes, "header.docx", None, None).unwrap();
  let sec_text = snapshot_plain_text(&prepared_sec);
  assert!(sec_text.contains("VisibleHeader"), "{sec_text}");
  assert!(!sec_text.contains("VanishedHeaderSecret"), "{sec_text}");

  // Compact XML bomb (> preview XML element budget) fails with `ImportError::TooLarge` before bridge.
  let mut bomb_xml =
    String::from(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#);
  bomb_xml.push_str(&"<w:p/>".repeat(120_000));
  bomb_xml.push_str("</w:body></w:document>");
  let bomb_docx = make_zip(&[("word/document.xml", bomb_xml.as_bytes())]);
  assert!(matches!(
    prepare_office_with_limits(&bomb_docx, "bomb.docx", None, None, OfficeDocumentLimits::PREVIEW),
    Err(ImportError::TooLarge)
  ));

  let non_word_cfb = craft_cfb::write_streams(craft_cfb::Version::V3, &[("Workbook", b"xls-data".as_slice())]).unwrap();
  assert_eq!(OfficeImportFormat::detect(&non_word_cfb, "budget"), None);
  assert_eq!(OfficeImportFormat::detect(&non_word_cfb, "budget.doc"), None);
}

#[test]
fn encrypted_docx_doc_and_odt_require_password_reject_wrong_and_unlock_with_right() {
  let secret_phrase = "Classified roadmap milestone 42";
  let pw = "correct-horse";

  // Encrypted `.docx` (OOXML Agile/Standard inside OLE CFB)
  let mut docx_doc = Document::new();
  docx_doc.core.title = "Locked DOCX".into();
  docx_doc.body = vec![para_block(Paragraph::with_text(
    secret_phrase,
    wordcraft_doc::CharProps::default(),
  ))];
  let plain_docx = wordcraft_docx::write(&docx_doc).unwrap();
  let locked_docx = wordcraft_docx::encrypt(&plain_docx, pw).unwrap();
  assert!(matches!(
    prepare_office_with_visuals(&locked_docx, "locked.docx", None, None),
    Err(ImportError::PasswordRequired)
  ));
  assert!(matches!(
    prepare_office_with_visuals(&locked_docx, "locked.docx", Some("wrong"), None),
    Err(ImportError::InvalidPassword)
  ));
  let unlocked_docx = prepare_office_with_visuals(&locked_docx, "locked.docx", Some(pw), None).expect("unlock .docx");
  assert!(snapshot_plain_text(&unlocked_docx).contains(secret_phrase));

  // Encrypted `.doc` (Word 97-2003 XOR obfuscation)
  let mut shared_doc = craft_wordmodel::Document::new();
  shared_doc.core.title = "Locked DOC".into();
  shared_doc.body = vec![
    craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
      secret_phrase,
      craft_wordmodel::CharProps::default(),
    ))
    .into(),
  ];
  let plain_doc = craft_doc_binary::write(&shared_doc).unwrap();
  let locked_doc = encrypt_doc_xor_fixture(&plain_doc, pw.as_bytes());
  assert!(matches!(
    prepare_office_with_visuals(&locked_doc, "locked.doc", None, None),
    Err(ImportError::PasswordRequired)
  ));
  assert!(matches!(
    prepare_office_with_visuals(&locked_doc, "locked.doc", Some("wrong"), None),
    Err(ImportError::InvalidPassword)
  ));
  let unlocked_doc = prepare_office_with_visuals(&locked_doc, "locked.doc", Some(pw), None).expect("unlock .doc");
  assert!(snapshot_plain_text(&unlocked_doc).contains(secret_phrase));

  // Encrypted `.odt` (ODF 1.3 AES-256-CBC + PBKDF2)
  let plain_odt = craft_odf::text::export(&shared_doc).unwrap();
  let locked_odt = craft_odf::text::encrypt(&plain_odt, pw).unwrap();
  assert!(matches!(
    prepare_office_with_visuals(&locked_odt, "locked.odt", None, None),
    Err(ImportError::PasswordRequired)
  ));
  assert!(matches!(
    prepare_office_with_visuals(&locked_odt, "locked.odt", Some("wrong"), None),
    Err(ImportError::InvalidPassword)
  ));
  let unlocked_odt = prepare_office_with_visuals(&locked_odt, "locked.odt", Some(pw), None).expect("unlock .odt");
  assert!(snapshot_plain_text(&unlocked_odt).contains(secret_phrase));
}

#[test]
fn cycle6_bounds_fodt_parsing_display_equation_objects_and_secondary_story_hygiene() {
  // A6-8: Pre-allocation RTF block bomb fails closed with `ImportError::TooLarge`.
  let rtf_bomb = format!("{{\\rtf1\\ansi {}}}", "\\\n".repeat(50_000));
  assert!(matches!(
    prepare_office_with_limits(
      rtf_bomb.as_bytes(),
      "bomb.rtf",
      None,
      None,
      OfficeDocumentLimits::PREVIEW,
    ),
    Err(ImportError::TooLarge)
  ));

  // A6-9: RTF comment-range marker flood completes quickly in linear time.
  let rtf_comment_flood = format!(
    "{{\\rtf1\\ansi {{\\*\\annotation note}} {}Hello}}",
    "{\\*\\atrfstart 0}".repeat(5_000)
  );
  let prepared_rtf = prepare_office_with_limits(
    rtf_comment_flood.as_bytes(),
    "flood.rtf",
    None,
    None,
    OfficeDocumentLimits::PREVIEW,
  )
  .expect("linear RTF comment marker handling");
  assert!(snapshot_plain_text(&prepared_rtf).contains("Hello"));

  // A6-10: Compact ODT XML element/block bomb fails closed with `ImportError::TooLarge`.
  let odt_bomb_xml = format!(
    r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text>{}</office:text></office:body></office:document-content>"#,
    "<text:p/>".repeat(60_000)
  );
  let mut odt_buf = std::io::Cursor::new(Vec::new());
  {
    use std::io::Write as _;
    let mut writer = zip::ZipWriter::new(&mut odt_buf);
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.start_file("mimetype", stored).unwrap();
    writer.write_all(b"application/vnd.oasis.opendocument.text").unwrap();
    let deflated = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    writer.start_file("content.xml", deflated).unwrap();
    writer.write_all(odt_bomb_xml.as_bytes()).unwrap();
    writer.finish().unwrap();
  }
  let odt_bomb = odt_buf.into_inner();
  assert!(matches!(
    prepare_office_with_limits(&odt_bomb, "bomb.odt", None, None, OfficeDocumentLimits::PREVIEW),
    Err(ImportError::TooLarge)
  ));

  // B6-4: Valid FODT with leading comment mentioning `<office:document>`, quoted `>` in an
  // attribute value, and single-quoted `office:mimetype` imports cleanly.
  let fodt = b"<!-- template for <office:document> -->\n<office:document xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:x=\"urn:example\" x:note=\"a>b\"\n\toffice:mimetype='application/vnd.oasis.opendocument.text'><office:body><office:text><text:p>Flat ODT survives</text:p></office:text></office:body></office:document>";
  let prepared_fodt = prepare_office_with_visuals(fodt, "note.fodt", None, None).expect("import quoted FODT");
  assert!(snapshot_plain_text(&prepared_fodt).contains("Flat ODT survives"));

  // B6-1 + B6-3: Display equation sharing a paragraph with a footnote preserves the footnote,
  // unreferenced/deleted TextBox stories do not leak, and hidden-only header tables do not emit `" | "`.
  let mut doc = craft_wordmodel::Document::new();
  let mut eq_para = craft_wordmodel::Paragraph::new();
  eq_para
    .insert_object(
      0,
      craft_wordmodel::InlineObject::Equation {
        math: craft_wordmodel::math::Math::default(),
        linear: "x^2 + y^2".into(),
        display: true,
      },
      &craft_wordmodel::CharProps::default(),
    )
    .unwrap();
  eq_para
    .insert_object(
      eq_para.text.len(),
      craft_wordmodel::InlineObject::NoteRef {
        id: 1,
        kind: craft_wordmodel::para::NoteKind::Footnote,
        custom: String::new(),
      },
      &craft_wordmodel::CharProps::default(),
    )
    .unwrap();
  doc.body = vec![craft_wordmodel::Block::Para(eq_para).into()];
  doc.parts.insert(
    1,
    craft_wordmodel::Part {
      kind: craft_wordmodel::PartKind::Footnote,
      blocks: vec![
        craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
          "Equation proof note",
          craft_wordmodel::CharProps::default(),
        ))
        .into(),
      ],
      body: Default::default(),
    },
  );
  // Unreferenced/orphan TextBox must not resurrect as visible prose.
  doc.parts.insert(
    2,
    craft_wordmodel::Part {
      kind: craft_wordmodel::PartKind::TextBox,
      blocks: vec![
        craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
          "DeletedTextBoxSecret",
          craft_wordmodel::CharProps::default(),
        ))
        .into(),
      ],
      body: Default::default(),
    },
  );
  // Header with a 2-column table whose cells contain only hidden text must not emit `" | "`.
  let hidden_props = craft_wordmodel::CharProps {
    hidden: Some(true),
    ..Default::default()
  };
  let mut hdr_table = craft_wordmodel::Table::new(1, 2, 468.0);
  hdr_table.rows[0].cells[0].blocks =
    vec![craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text("SecretA", hidden_props.clone())).into()];
  hdr_table.rows[0].cells[1].blocks =
    vec![craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text("SecretB", hidden_props)).into()];
  doc.parts.insert(
    3,
    craft_wordmodel::Part {
      kind: craft_wordmodel::PartKind::Header,
      blocks: vec![craft_wordmodel::Block::Table(hdr_table).into()],
      body: Default::default(),
    },
  );
  doc.last_section.headers.default = Some(3);
  let converted = wordcraft_docx::from_shared_model(doc).unwrap();
  let docx_bytes = wordcraft_docx::write(&converted).unwrap();
  let prepared = prepare_office_with_visuals(&docx_bytes, "eq-and-tb.docx", None, None).expect("import docx");
  let text = snapshot_plain_text(&prepared);
  assert!(text.contains("{x}^{2}+{y}^{2}"), "{text}");
  assert!(text.contains("Equation proof note"), "{text}");
  assert!(!text.contains("DeletedTextBoxSecret"), "{text}");
  assert!(!text.contains("[Word header]"), "{text}");
  assert!(!text.contains("SecretA"), "{text}");
}

#[test]
fn cycle7_bounds_and_fidelity_checkbox_equation_hidden_media_and_stories() {
  // A7-6 / B7-2: Single-paragraph ODT with >400k `<text:span/>` exceeds `PREVIEW` `max_xml_elements` and fails closed.
  let odt_span_xml = format!(
    r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text><text:p>{}ok</text:p></office:text></office:body></office:document-content>"#,
    "<text:span/>".repeat(450_000)
  );
  let mut odt_buf = std::io::Cursor::new(Vec::new());
  {
    use std::io::Write as _;
    let mut writer = zip::ZipWriter::new(&mut odt_buf);
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.start_file("mimetype", stored).unwrap();
    writer.write_all(b"application/vnd.oasis.opendocument.text").unwrap();
    let deflated = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    writer.start_file("content.xml", deflated).unwrap();
    writer.write_all(odt_span_xml.as_bytes()).unwrap();
    writer.finish().unwrap();
  }
  assert!(matches!(
    prepare_office_with_limits(
      &odt_buf.into_inner(),
      "span-bomb.odt",
      None,
      None,
      OfficeDocumentLimits::PREVIEW,
    ),
    Err(ImportError::TooLarge)
  ));

  // A7-7: Single-paragraph RTF inline amplification bomb (distinct formatted runs) fails closed with `TooLarge`.
  let rtf_inline_bomb = format!("{{\\rtf1\\ansi {}}}", "{\\b a}{\\i a}".repeat(300_000));
  assert!(matches!(
    prepare_office_with_limits(
      rtf_inline_bomb.as_bytes(),
      "inline-bomb.rtf",
      None,
      None,
      OfficeDocumentLimits::PREVIEW,
    ),
    Err(ImportError::TooLarge)
  ));

  // A7-8: DOCX with 25k inline bookmarks completes linearly (no O(N^2) `object_at` hang).
  let mut bm_doc = Document::new();
  let mut bm_para = Paragraph::new();
  for idx in 0..25_000usize {
    bm_para
      .insert_object(
        bm_para.text.len(),
        InlineObject::BookmarkStart {
          name: format!("b{idx}"),
        },
        &CharProps::default(),
      )
      .unwrap();
  }
  bm_para
    .insert_text(bm_para.text.len(), "Linear bookmark tail", &CharProps::default())
    .unwrap();
  bm_doc.body = vec![para_block(bm_para)];
  let bm_bytes = wordcraft_docx::write(&bm_doc).unwrap();
  let bm_prepared = prepare_docx(&bm_bytes, "bookmarks.docx").expect("linear bookmark import");
  assert!(snapshot_plain_text(&bm_prepared).contains("Linear bookmark tail"));

  // B7-1 + B7-4 + B7-6 + B7-7:
  // - Checkbox + inline image must not panic; checkbox + inline LaTeX preserves formula.
  // - Numbered list item with display equation + trailing text keeps numbering intact (1, 2).
  // - Hidden `Graphic` does not leak `[Diagram: ...]`, and hidden `Image` does not swallow `Caption`.
  // - TextBox inside referenced Footnote is preserved; inactive `first`/`even` header does not leak.
  let mut doc = Document::new();
  let mut png_bytes = Vec::new();
  DynamicImage::new_rgba8(2, 2)
    .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
    .unwrap();
  doc.media.insert("pic1.png".into(), png_bytes.into());

  // B7-1a: Checkbox + space + inline image
  let make_checkbox = |checked: bool| {
    Box::new(wordcraft_doc::control::ContentControl::new(
      wordcraft_doc::ControlKind::CheckBox {
        checked,
        checked_char: '☑',
        checked_font: String::new(),
        unchecked_char: '☐',
        unchecked_font: String::new(),
      },
    ))
  };
  let mut cb_img_para = Paragraph::new();
  cb_img_para
    .insert_object(
      0,
      InlineObject::ControlStart {
        control: make_checkbox(true),
      },
      &CharProps::default(),
    )
    .unwrap();
  cb_img_para
    .insert_object(cb_img_para.text.len(), InlineObject::ControlEnd, &CharProps::default())
    .unwrap();
  cb_img_para
    .insert_text(cb_img_para.text.len(), " ", &CharProps::default())
    .unwrap();
  cb_img_para
    .insert_object(
      cb_img_para.text.len(),
      InlineObject::Image {
        media: "pic1.png".into(),
        alt: "Task figure".into(),
        w: 20.0,
        h: 20.0,
        crop: [0.0; 4],
        fx: Default::default(),
        ole: None,
        float: Default::default(),
      },
      &CharProps::default(),
    )
    .unwrap();

  // B7-1b: Checkbox + space + inline LaTeX
  let mut cb_eq_para = Paragraph::new();
  cb_eq_para
    .insert_object(
      0,
      InlineObject::ControlStart {
        control: make_checkbox(false),
      },
      &CharProps::default(),
    )
    .unwrap();
  cb_eq_para
    .insert_object(cb_eq_para.text.len(), InlineObject::ControlEnd, &CharProps::default())
    .unwrap();
  cb_eq_para
    .insert_text(cb_eq_para.text.len(), " ", &CharProps::default())
    .unwrap();
  cb_eq_para
    .insert_object(
      cb_eq_para.text.len(),
      InlineObject::Equation {
        math: wordcraft_doc::math::Math::default(),
        linear: "a^2+b^2".into(),
        display: false,
      },
      &CharProps::default(),
    )
    .unwrap();

  // B7-4: Numbered list item 1 with display equation + trailing prose, then item 2
  let list_num = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
  let mut list_eq_para = Paragraph::with_text("Before eq ", CharProps::default());
  list_eq_para.props.numbering = Some(NumRef {
    num: list_num,
    level: 0,
  });
  list_eq_para
    .insert_object(
      list_eq_para.text.len(),
      InlineObject::Equation {
        math: wordcraft_doc::math::Math::default(),
        linear: "E=mc^2".into(),
        display: true,
      },
      &CharProps::default(),
    )
    .unwrap();
  list_eq_para
    .insert_text(list_eq_para.text.len(), " after eq", &CharProps::default())
    .unwrap();
  let mut list_next = Paragraph::with_text("Second numbered item", CharProps::default());
  list_next.props.numbering = Some(NumRef {
    num: list_num,
    level: 0,
  });

  // B7-6a: Hidden Graphic + visible anchor text
  let mut hidden_gfx_para = Paragraph::with_text("Visible neighbor", CharProps::default());
  let hidden_float = wordcraft_doc::para::Float {
    hidden: true,
    ..wordcraft_doc::para::Float::default()
  };
  hidden_gfx_para
    .insert_object(
      hidden_gfx_para.text.len(),
      InlineObject::Graphic {
        w: 10.0,
        h: 10.0,
        alt: "HiddenDiagramSecret".into(),
        float: hidden_float.clone(),
        graphic: Arc::new(wordcraft_doc::graphic::Graphic::default()),
      },
      &CharProps::default(),
    )
    .unwrap();

  // B7-6b: Hidden Image followed by visible Caption with matching text
  let mut hidden_img_para = Paragraph::new();
  hidden_img_para
    .insert_object(
      0,
      InlineObject::Image {
        media: "pic1.png".into(),
        alt: "Preserved Caption Text".into(),
        w: 20.0,
        h: 20.0,
        crop: [0.0; 4],
        fx: Default::default(),
        ole: None,
        float: hidden_float,
      },
      &CharProps::default(),
    )
    .unwrap();
  let visible_caption = Paragraph::with_text("Preserved Caption Text", CharProps::default()).styled("Caption");

  // B7-7a: Footnote containing a visible Shape/TextBox
  let fn_tb_id = doc.add_part(
    wordcraft_doc::PartKind::TextBox,
    vec![para_block(Paragraph::with_text(
      "FootnoteTextBoxVisible",
      CharProps::default(),
    ))],
  );
  let mut fn_body_para = Paragraph::with_text("Footnote prose ", CharProps::default());
  fn_body_para
    .insert_object(
      fn_body_para.text.len(),
      InlineObject::Shape {
        kind: wordcraft_doc::para::ShapeKind::Rectangle,
        w: 100.0,
        h: 40.0,
        fill: None,
        stroke: None,
        stroke_width: 0.0,
        float: Default::default(),
        story: Some(fn_tb_id),
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
      },
      &CharProps::default(),
    )
    .unwrap();
  let fn_id = doc.add_part(wordcraft_doc::PartKind::Footnote, vec![para_block(fn_body_para)]);
  let mut fn_anchor_para = Paragraph::with_text("See note", CharProps::default());
  fn_anchor_para
    .insert_object(
      fn_anchor_para.text.len(),
      InlineObject::NoteRef {
        id: fn_id,
        kind: wordcraft_doc::para::NoteKind::Footnote,
        custom: String::new(),
      },
      &CharProps::default(),
    )
    .unwrap();

  // B7-7b: Inactive `first` and `even` headers (`title_page = false`, `even_odd_headers = false`)
  let first_hdr = doc.add_part(
    wordcraft_doc::PartKind::Header,
    vec![para_block(Paragraph::with_text(
      "DormantFirstHeaderSecret",
      CharProps::default(),
    ))],
  );
  let even_hdr = doc.add_part(
    wordcraft_doc::PartKind::Header,
    vec![para_block(Paragraph::with_text(
      "DormantEvenHeaderSecret",
      CharProps::default(),
    ))],
  );
  doc.last_section.title_page = false;
  doc.settings.even_odd_headers = false;
  doc.last_section.headers.first = Some(first_hdr);
  doc.last_section.headers.even = Some(even_hdr);

  doc.body = vec![
    para_block(cb_img_para),
    para_block(cb_eq_para),
    para_block(list_eq_para),
    para_block(list_next),
    para_block(hidden_gfx_para),
    para_block(hidden_img_para),
    para_block(visible_caption),
    para_block(fn_anchor_para),
  ];

  let mut mapper = Mapper::new(&doc, "Cycle7 Fidelity", 64, 8 * 1024 * 1024, 10_000, None);
  mapper.map_body().expect("map_body without panic");
  let snapshot = mapper.builder.encode();
  let extracted = yjs::extract_text_from_yjs(&snapshot).expect("extract text");
  assert!(
    extracted.markdown.contains("a^{2}+b^{2}") || extracted.markdown.contains("{a}^{2}+{b}^{2}"),
    "{}",
    extracted.markdown
  );
  assert!(
    extracted.markdown.contains("Preserved Caption Text"),
    "{}",
    extracted.markdown
  );
  assert!(
    !extracted.markdown.contains("HiddenDiagramSecret"),
    "{}",
    extracted.markdown
  );
  assert!(
    extracted.markdown.contains("FootnoteTextBoxVisible"),
    "{}",
    extracted.markdown
  );
  assert!(
    !extracted.markdown.contains("DormantFirstHeaderSecret"),
    "{}",
    extracted.markdown
  );
  assert!(
    !extracted.markdown.contains("DormantEvenHeaderSecret"),
    "{}",
    extracted.markdown
  );
  assert_eq!(mapper.assets.len(), 1, "checkbox inline image retained");

  // Verify B7-4: exactly TWO numbered list items (orders 1 and 2, NOT 3)
  let ydoc = YDoc::new();
  ydoc
    .transact_mut()
    .apply_update(Update::decode_v1(&snapshot).unwrap())
    .unwrap();
  let txn = ydoc.transact();
  let blocks = txn.get_map("blocks").unwrap();
  let mut numbered_orders: Vec<f64> = Vec::new();
  for (_, block) in blocks.iter(&txn) {
    if let yrs::Out::YMap(map) = block
      && matches!(map.get(&txn, "prop:type"), Some(yrs::Out::Any(yrs::Any::String(t))) if t.as_ref() == "numbered")
      && let Some(yrs::Out::Any(yrs::Any::Number(order))) = map.get(&txn, "prop:order")
      && let Some(value) = order.as_f64()
    {
      numbered_orders.push(value);
    }
  }
  numbered_orders.sort_by(|a, b| a.total_cmp(b));
  assert_eq!(numbered_orders, vec![1.0, 2.0]);

  // B7-6c: Deleted/hidden RTF footnote must not leak into imported document.
  let rtf_deleted_note =
    br"{\rtf1\ansi Keep{\deleted{\footnote DeletedRtfNoteSecret}}{\v{\footnote HiddenRtfNoteSecret}}.}";
  let rtf_prepared = prepare_office_with_visuals(rtf_deleted_note, "rev-note.rtf", None, None).expect("import rtf");
  let rtf_text = snapshot_plain_text(&rtf_prepared);
  assert!(rtf_text.contains("Keep"), "{rtf_text}");
  assert!(!rtf_text.contains("DeletedRtfNoteSecret"), "{rtf_text}");
  assert!(!rtf_text.contains("HiddenRtfNoteSecret"), "{rtf_text}");
}

#[test]
fn cycle8_bounds_and_fidelity_checkbox_del_hidden_fields_ruby_rtf_odf_and_caption() {
  use std::io::Write as _;
  use wordcraft_doc::para::{InlineObject, Paragraph};
  use wordcraft_doc::props::CharProps;
  use wordcraft_doc::styles::{Style, StyleKind};
  use wordcraft_doc::{Document, Revision, RevisionKind};

  // B8-1(1) + B8-6 + B8-7 via Document + Mapper:
  let mut doc = Document::new();
  doc.revisions.push(Revision::new(RevisionKind::Delete, "Reviewer", ""));
  let mut hidden_heading_style = Style {
    id: "HiddenHeading".into(),
    name: "HiddenHeading".into(),
    kind: StyleKind::Paragraph,
    ..Default::default()
  };
  hidden_heading_style.para.outline_level = Some(0);
  hidden_heading_style.chr.hidden = Some(true);
  std::sync::Arc::make_mut(&mut doc.styles)
    .styles
    .push(hidden_heading_style);

  // 1. B8-1(1): Checkbox SDT whose closing ControlEnd sits inside a deleted run must NOT
  //    swallow the following visible task text.
  let mut cb_del_end = Paragraph::new();
  let cb_ctl = wordcraft_doc::control::ContentControl::new(wordcraft_doc::ControlKind::CheckBox {
    checked: true,
    checked_char: '☑',
    checked_font: String::new(),
    unchecked_char: '☐',
    unchecked_font: String::new(),
  });
  cb_del_end
    .insert_object(
      0,
      InlineObject::ControlStart {
        control: Box::new(cb_ctl),
      },
      &CharProps::default(),
    )
    .unwrap();
  let at = cb_del_end.text.len();
  cb_del_end
    .insert_text(
      at,
      "x",
      &CharProps {
        del: Some(0),
        ..Default::default()
      },
    )
    .unwrap();
  let at = cb_del_end.text.len();
  cb_del_end
    .insert_object(
      at,
      InlineObject::ControlEnd,
      &CharProps {
        del: Some(0),
        ..Default::default()
      },
    )
    .unwrap();
  let at = cb_del_end.text.len();
  cb_del_end
    .insert_text(at, " VisibleTaskAfterDeletedControlEnd", &CharProps::default())
    .unwrap();

  // 2. B8-6: Paragraph styled with a hidden heading style, visible head, display equation,
  //    and style-inherited hidden tail must keep the tail hidden after splitting.
  let mut split_hidden_heading = Paragraph::new();
  split_hidden_heading.props.style = Some("HiddenHeading".into());
  split_hidden_heading
    .insert_text(
      0,
      "VisibleHead",
      &CharProps {
        hidden: Some(false),
        ..Default::default()
      },
    )
    .unwrap();
  let at = split_hidden_heading.text.len();
  split_hidden_heading
    .insert_object(
      at,
      InlineObject::Equation {
        linear: "x+1".into(),
        display: true,
        math: Default::default(),
      },
      &CharProps {
        hidden: Some(false),
        ..Default::default()
      },
    )
    .unwrap();
  let at = split_hidden_heading.text.len();
  split_hidden_heading
    .insert_text(at, "StyleHiddenTailSecret", &CharProps::default())
    .unwrap();

  // 3. B8-7: Caption with a hyperlink matching image alt must NOT be collapsed.
  let mut img_bytes = Vec::new();
  image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255]))
    .write_to(&mut std::io::Cursor::new(&mut img_bytes), image::ImageFormat::Png)
    .unwrap();
  let media_key = doc.add_media(img_bytes, "png");
  let mut img_para = Paragraph::new();
  img_para
    .insert_object(
      0,
      InlineObject::Image {
        media: media_key,
        w: 40.0,
        h: 40.0,
        alt: "Linked Figure Caption".into(),
        float: Default::default(),
        crop: [0.0; 4],
        fx: Default::default(),
        ole: None,
      },
      &CharProps::default(),
    )
    .unwrap();
  let mut linked_caption = Paragraph::new();
  linked_caption.props.style = Some("Caption".into());
  linked_caption
    .insert_text(
      0,
      "Linked Figure Caption",
      &CharProps {
        link: Some("https://example.com/fig".into()),
        ..Default::default()
      },
    )
    .unwrap();

  doc.body = vec![
    para_block(cb_del_end),
    para_block(split_hidden_heading),
    para_block(img_para),
    para_block(linked_caption),
  ];

  let mut mapper = Mapper::new(&doc, "Cycle8 Fidelity", 64, 8 * 1024 * 1024, 10_000, None);
  mapper.map_body().expect("map_body");
  let snapshot = mapper.builder.encode();
  let extracted = yjs::extract_text_from_yjs(&snapshot).expect("extract text");
  assert!(
    extracted.markdown.contains("VisibleTaskAfterDeletedControlEnd"),
    "{}",
    extracted.markdown
  );
  assert!(extracted.markdown.contains("VisibleHead"), "{}", extracted.markdown);
  assert!(
    !extracted.markdown.contains("StyleHiddenTailSecret"),
    "{}",
    extracted.markdown
  );
  assert!(
    extracted.markdown.contains("https://example.com/fig"),
    "linked caption must not be collapsed: {}",
    extracted.markdown
  );

  // 4. B8-1(2) + B8-2: Raw OOXML DOCX with mixed-visibility field result + vanished ruby run +
  //    SDT with inner vanished text keeps visible text and drops vanished text.
  let mut docx_buf = std::io::Cursor::new(Vec::new());
  {
    let mut zip = zip::ZipWriter::new(&mut docx_buf);
    let opts = zip::write::SimpleFileOptions::default();
    zip.start_file("[Content_Types].xml", opts).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
      )
      .unwrap();
    zip.start_file("_rels/.rels", opts).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
      )
      .unwrap();
    zip.start_file("word/document.xml", opts).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">
<w:body>
  <w:p>
    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
    <w:r><w:instrText>REF foo</w:instrText></w:r>
    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
    <w:r><w:t>VisibleField</w:t></w:r>
    <w:r><w:rPr><w:vanish/></w:rPr><w:t>HiddenFieldSecret</w:t></w:r>
    <w:r><w:fldChar w:fldCharType="end"/></w:r>
  </w:p>
  <w:p>
    <w:r><w:ruby><w:rt><w:r><w:rPr><w:vanish/></w:rPr><w:t>HiddenRtSecret</w:t></w:r><w:r><w:t>VisibleRt</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>BaseText</w:t></w:r><w:r><w:rPr><w:vanish/></w:rPr><w:t>HiddenBaseSecret</w:t></w:r></w:rubyBase></w:ruby></w:r>
  </w:p>
  <w:p>
    <w:sdt><w:sdtPr><w14:checkbox><w14:checked w14:val="1"/></w14:checkbox></w:sdtPr><w:sdtContent><w:r><w:rPr><w:vanish/></w:rPr><w:t>X</w:t></w:r></w:sdtContent></w:sdt>
    <w:r><w:t>AfterVanishedCheckbox</w:t></w:r>
  </w:p>
</w:body>
</w:document>"#,
      )
      .unwrap();
    zip.finish().unwrap();
  }
  let docx_prepared = prepare_office_with_visuals(&docx_buf.into_inner(), "mixed.docx", None, None).unwrap();
  let docx_text = snapshot_plain_text(&docx_prepared);
  assert!(docx_text.contains("VisibleField"), "{docx_text}");
  assert!(!docx_text.contains("HiddenFieldSecret"), "{docx_text}");
  assert!(docx_text.contains("BaseText"), "{docx_text}");
  assert!(!docx_text.contains("HiddenRtSecret"), "{docx_text}");
  assert!(!docx_text.contains("HiddenBaseSecret"), "{docx_text}");
  assert!(docx_text.contains("AfterVanishedCheckbox"), "{docx_text}");

  // 5. B8-4: ODF hidden section (`text:display="none"`) in header AND body hides text,
  //    annotations, and shapes.
  let fodt = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"
office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.text">
<office:master-styles>
  <style:master-page style:name="Standard">
    <style:header>
      <text:section text:name="HdrSec" text:display="none">
        <text:p>HiddenHeaderSectionSecret</text:p>
      </text:section>
      <text:p>VisibleHeader</text:p>
    </style:header>
  </style:master-page>
</office:master-styles>
<office:body>
  <office:text>
    <text:p>VisibleBody</text:p>
    <text:section text:name="BodySec" text:display="none">
      <text:p>HiddenBodyText<office:annotation><text:p>HiddenAnnotationSecret</text:p></office:annotation><draw:frame svg:width="40pt" svg:height="20pt"><draw:text-box><text:p>HiddenShapeTextSecret</text:p></draw:text-box></draw:frame></text:p>
    </text:section>
  </office:text>
</office:body>
</office:document>"#;
  let fodt_prepared = prepare_office_with_visuals(fodt, "hidden-sec.fodt", None, None).unwrap();
  let fodt_text = snapshot_plain_text(&fodt_prepared);
  assert!(fodt_text.contains("VisibleBody"), "{fodt_text}");
  assert!(!fodt_text.contains("HiddenHeaderSectionSecret"), "{fodt_text}");
  assert!(!fodt_text.contains("HiddenBodyText"), "{fodt_text}");
  assert!(!fodt_text.contains("HiddenAnnotationSecret"), "{fodt_text}");
  assert!(!fodt_text.contains("HiddenShapeTextSecret"), "{fodt_text}");

  // 6. B8-5 / A8-5 / A8-9: RTF hidden/deleted pictures and hidden footnote ref do not leak.
  let rtf = br"{\rtf1\ansi Keep{\v{\*\shppict{\pict\pngblip 89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63000100000500010d0a2db40000000049454e44ae426082}}}{\v\chdate}.}";
  let rtf_prepared = prepare_office_with_visuals(rtf, "hidden-rtf.rtf", None, None).unwrap();
  let rtf_text = snapshot_plain_text(&rtf_prepared);
  assert!(rtf_text.contains("Keep"), "{rtf_text}");
  assert!(
    rtf_prepared.assets.is_empty(),
    "hidden RTF pict must not import as asset"
  );
}

#[test]
fn cycle9_blocks_hidden_and_deleted_leaks_across_docx_odf_and_rtf() {
  use std::io::Write;

  // 1. DOCX: vanished OMML math, hidden nested group, ruby delText/char-style hidden,
  //    block SDT checkbox with vanished inner run, tracked-deleted table row (`w:trPr/w:del`),
  //    and deeply nested table fallback (> MAX_TABLE_DEPTH).
  let mut deep_tbl = String::from(
    r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>DeepVisible</w:t></w:r><w:del w:id="9" w:author="A"><w:r><w:delText>DeepDelSecret</w:delText></w:r></w:del><w:r><w:rPr><w:vanish/></w:rPr><w:t>DeepVanishSecret</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>DEEPINSTRSECRET</w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:tc></w:tr></w:tbl>"#,
  );
  for _ in 0..25 {
    deep_tbl = format!("<w:tbl><w:tr><w:tc>{deep_tbl}</w:tc></w:tr></w:tbl>");
  }
  let mut docx_buf = std::io::Cursor::new(Vec::new());
  {
    let mut zip = zip::ZipWriter::new(&mut docx_buf);
    let opts = zip::write::SimpleFileOptions::default();
    zip.start_file("[Content_Types].xml", opts).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>"#,
      )
      .unwrap();
    zip.start_file("_rels/.rels", opts).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
      )
      .unwrap();
    zip.start_file("word/_rels/document.xml.rels", opts).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdStyles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#,
      )
      .unwrap();
    zip.start_file("word/styles.xml", opts).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?><w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="character" w:styleId="HideChar"><w:name w:val="HideChar"/><w:rPr><w:vanish/></w:rPr></w:style></w:styles>"#,
      )
      .unwrap();
    zip.start_file("word/document.xml", opts).unwrap();
    let xml = format!(
      r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math"
xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"
xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
xmlns:wpg="http://schemas.microsoft.com/office/word/2010/wordprocessingGroup"
xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
<w:body>
  <w:p>
    <m:oMath>
      <m:r><m:t>x+1</m:t></m:r>
      <m:r><w:rPr><w:vanish/></w:rPr><m:t>HIDDEN_MATH_SECRET</m:t></m:r>
      <w:r><w:rPr><w:vanish/></w:rPr><w:t>HIDDEN_WMATH_SECRET</w:t></w:r>
    </m:oMath>
  </w:p>
  <w:p>
    <w:r><w:ruby><w:rt><w:r><w:rPr><w:rStyle w:val="HideChar"/></w:rPr><w:t>HiddenRubyCharSecret</w:t></w:r><w:r><w:delText>DeletedRubySecret</w:delText></w:r></w:rt><w:rubyBase><w:r><w:t>VisibleRubyBase</w:t></w:r></w:rubyBase></w:ruby></w:r>
  </w:p>
  <w:p>
    <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="1" name="OuterGroup"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingGroup"><wpg:wgp><wpg:cNvGrpSpPr/><wpg:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/><a:chOff x="0" y="0"/><a:chExt cx="914400" cy="457200"/></a:xfrm></wpg:grpSpPr><wpg:grpSp><wpg:cNvPr id="2" name="HiddenSubGroup" hidden="1"/><wpg:cNvGrpSpPr/><wpg:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/><a:chOff x="0" y="0"/><a:chExt cx="914400" cy="457200"/></a:xfrm></wpg:grpSpPr><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>HiddenSubGroupSecret</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></wpg:grpSp></wpg:wgp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
  </w:p>
  <w:sdt>
    <w:sdtPr><w14:checkbox><w14:checked w14:val="1"/></w14:checkbox></w:sdtPr>
    <w:sdtContent><w:p><w:r><w:rPr><w:vanish/></w:rPr><w:t>X</w:t></w:r><w:r><w:t>BlockSdtVisible</w:t></w:r></w:p></w:sdtContent>
  </w:sdt>
  <w:tbl>
    <w:tr><w:trPr><w:del w:id="5" w:author="A"/></w:trPr><w:tc><w:p><w:r><w:t>DeletedRowSecret</w:t></w:r></w:p></w:tc></w:tr>
    <w:tr><w:tc><w:p><w:r><w:t>KeptRowVisible</w:t></w:r></w:p></w:tc></w:tr>
  </w:tbl>
  {deep_tbl}
</w:body>
</w:document>"#
    );
    zip.write_all(xml.as_bytes()).unwrap();
    zip.finish().unwrap();
  }
  let docx_bytes = docx_buf.into_inner();
  let docx_prepared = prepare_office_with_visuals(&docx_bytes, "cycle9.docx", None, None).unwrap();
  let docx_text = snapshot_plain_text(&docx_prepared);
  assert!(docx_text.contains("VisibleRubyBase"), "{docx_text}");
  assert!(docx_text.contains("KeptRowVisible"), "{docx_text}");
  assert!(
    docx_text.contains(r#""todoChecked":true"#),
    "block SDT checkbox must survive inner vanished run: {docx_text}"
  );
  // Verify deep nested table fallback (> MAX_TABLE_DEPTH) via `craft_docx::read` directly:
  // keeps `DeepVisible` while dropping deleted/vanished/field-instruction secrets.
  let raw_docx = wordcraft_docx::read(&docx_bytes).expect("wordcraft_docx::read");
  let raw_json = serde_json::to_string(&raw_docx).expect("serialize raw docx");
  assert!(raw_json.contains("DeepVisible"), "{raw_json}");
  for redacted_marker in [
    "HIDDEN_MATH_SECRET",
    "HIDDEN_WMATH_SECRET",
    "HiddenRubyCharSecret",
    "DeletedRubySecret",
    "HiddenSubGroupSecret",
    "DeletedRowSecret",
    "DeepDelSecret",
    "DeepVanishSecret",
    "DEEPINSTRSECRET",
  ] {
    assert!(
      !docx_text.contains(redacted_marker),
      "leaked {redacted_marker}: {docx_text}"
    );
  }
  for deep_redacted_marker in ["DeepDelSecret", "DeepVanishSecret", "DEEPINSTRSECRET"] {
    assert!(
      !raw_json.contains(deep_redacted_marker),
      "leaked {deep_redacted_marker} in raw docx"
    );
  }

  // 2. ODF: default-style `text:display="none"` with explicit `text:display="true"` visible
  //    override, `text:hidden-text`, `text:hidden-paragraph`, hidden-section loose drawing,
  //    and hidden/deleted ruby & placeholder.
  let fodt = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"
office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.text">
<office:styles>
  <style:default-style style:family="paragraph">
    <style:text-properties text:display="none"/>
  </style:default-style>
  <style:style style:name="ShowSpan" style:family="text">
    <style:text-properties text:display="true"/>
  </style:style>
  <style:style style:name="ShowPara" style:family="paragraph">
    <style:text-properties text:display="true"/>
  </style:style>
</office:styles>
<office:body>
  <office:text>
    <text:p>DefaultHiddenSecret<text:span text:style-name="ShowSpan">ExplicitlyShown</text:span></text:p>
    <text:p text:style-name="ShowPara"><text:hidden-text text:is-hidden="true" text:string-value="HiddenFieldSecret">HiddenFieldSecret</text:hidden-text>KeepPara</text:p>
    <text:p text:style-name="ShowPara"><text:hidden-paragraph text:is-hidden="true"/>HiddenParaWholeSecret</text:p>
    <text:section text:name="LooseHide" text:display="none">
      <draw:frame svg:width="40pt" svg:height="20pt"><draw:text-box><text:p>LooseSectionShapeSecret</text:p></draw:text-box></draw:frame>
    </text:section>
    <text:p><text:ruby><text:ruby-base>DefaultHiddenRubySecret</text:ruby-base><text:ruby-text>DefaultHiddenRtSecret</text:ruby-text></text:ruby><text:placeholder text:placeholder-type="text">DefaultHiddenPlaceholderSecret</text:placeholder></text:p>
  </office:text>
</office:body>
</office:document>"#;
  let fodt_prepared = prepare_office_with_visuals(fodt, "cycle9.fodt", None, None).unwrap();
  let fodt_text = snapshot_plain_text(&fodt_prepared);
  assert!(fodt_text.contains("ExplicitlyShown"), "{fodt_text}");
  assert!(fodt_text.contains("KeepPara"), "{fodt_text}");
  for redacted_marker in [
    "DefaultHiddenSecret",
    "HiddenFieldSecret",
    "HiddenParaWholeSecret",
    "LooseSectionShapeSecret",
    "DefaultHiddenRubySecret",
    "DefaultHiddenRtSecret",
    "DefaultHiddenPlaceholderSecret",
  ] {
    assert!(
      !fodt_text.contains(redacted_marker),
      "leaked {redacted_marker}: {fodt_text}"
    );
  }

  // 3. RTF: hidden `\shpgrp` and unsupported hidden `\shp` (`shapeType=75`, `fHidden=1`)
  //    must suppress `\shprslt` fallback text.
  let rtf = br"{\rtf1\ansi KeepRtf{\v{\shpgrp{\shprslt{\plain HiddenShpGrpSecret}}}}{\shp{\*\shpinst{\sp{\sn shapeType}{\sv 75}}{\sp{\sn fHidden}{\sv 1}}}{\shprslt{\plain HiddenShp75Secret}}}}";
  let rtf_prepared = prepare_office_with_visuals(rtf, "cycle9.rtf", None, None).unwrap();
  let rtf_text = snapshot_plain_text(&rtf_prepared);
  assert!(rtf_text.contains("KeepRtf"), "{rtf_text}");
  assert!(!rtf_text.contains("HiddenShpGrpSecret"), "{rtf_text}");
  assert!(!rtf_text.contains("HiddenShp75Secret"), "{rtf_text}");
}

#[test]
fn cycle10_prevents_deleted_table_loop_and_closes_non_displaying_fields_math_style_odf_and_rtf_leaks() {
  use std::io::Write as _;
  // 1. DOCX: all-deleted table (F10-1, must terminate without hanging), deleted-row callout
  //    frame & textbox (F10-2), non-displaying SET/XE fields (F10-10), and OMML character
  //    style `w:vanish` (F10-11).
  let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
  let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
  zip.start_file("[Content_Types].xml", opt).unwrap();
  zip
    .write_all(
      br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
</Types>"#,
    )
    .unwrap();
  zip.start_file("_rels/.rels", opt).unwrap();
  zip
    .write_all(
      br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
    )
    .unwrap();
  zip.start_file("word/_rels/document.xml.rels", opt).unwrap();
  zip
    .write_all(
      br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#,
    )
    .unwrap();
  zip.start_file("word/styles.xml", opt).unwrap();
  zip
    .write_all(
      br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:style w:type="character" w:styleId="HiddenMathChar">
  <w:name w:val="HiddenMathChar"/>
  <w:rPr><w:vanish/></w:rPr>
</w:style>
</w:styles>"#,
    )
    .unwrap();
  zip.start_file("word/document.xml", opt).unwrap();
  zip
    .write_all(
      br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">
<w:body>
  <w:p><w:r><w:t>BeforeDeletedTable</w:t></w:r></w:p>
  <w:tbl>
    <w:tr><w:trPr><w:del w:id="1" w:author="A"/></w:trPr><w:tc><w:p><w:r><w:t>AllDeletedTableCellSecret</w:t></w:r></w:p></w:tc></w:tr>
  </w:tbl>
  <w:tbl>
    <w:tblPr><w:tblStyle w:val="MyoxusCalloutFrame"/></w:tblPr>
    <w:tr><w:trPr><w:del w:id="2" w:author="A"/></w:trPr><w:tc><w:p><w:pPr><w:pStyle w:val="MyoxusCallout"/></w:pPr><w:r><w:t>DeletedCalloutSecret</w:t></w:r></w:p></w:tc></w:tr>
  </w:tbl>
  <w:p>
    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
    <w:r><w:instrText> SET secretVar 42 </w:instrText></w:r>
    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
    <w:r><w:t>SetFieldSecretResult</w:t></w:r>
    <w:r><w:fldChar w:fldCharType="end"/></w:r>
    <w:r><w:t>AfterFields</w:t></w:r>
  </w:p>
  <w:p>
    <m:oMath>
      <m:r><w:rPr><w:rStyle w:val="HiddenMathChar"/></w:rPr><m:t>StyleVanishMathSecret</m:t></m:r>
      <m:r><w:rPr><w:rStyle w:val="HiddenMathChar"/><w:vanish w:val="0"/></w:rPr><m:t>ShownMathOverride</m:t></m:r>
    </m:oMath>
  </w:p>
</w:body>
</w:document>"#,
    )
    .unwrap();
  let docx_bytes = zip.finish().unwrap().into_inner();
  let docx_prepared = prepare_office_with_visuals(&docx_bytes, "cycle10.docx", None, None).unwrap();
  let docx_text = snapshot_plain_text(&docx_prepared);
  assert!(docx_text.contains("BeforeDeletedTable"), "{docx_text}");
  assert!(docx_text.contains("AfterFields"), "{docx_text}");
  assert!(docx_text.contains("ShownMathOverride"), "{docx_text}");
  for redacted_marker in [
    "AllDeletedTableCellSecret",
    "DeletedCalloutSecret",
    "SetFieldSecretResult",
    "StyleVanishMathSecret",
  ] {
    assert!(
      !docx_text.contains(redacted_marker),
      "leaked {redacted_marker}: {docx_text}"
    );
  }

  // 2. ODF: nested named `<text:span>` inside hidden named style must stay hidden (F10-3),
  //    and explicitly visible `<text:ruby>` inside hidden paragraph must remain visible (F10-4).
  let fodt = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.text">
<office:styles>
  <style:style style:name="HiddenNamed" style:family="text">
    <style:text-properties text:display="none"/>
  </style:style>
  <style:style style:name="BoldNamed" style:family="text">
    <style:text-properties fo:font-weight="bold"/>
  </style:style>
  <style:style style:name="HiddenPara" style:family="paragraph">
    <style:text-properties text:display="none"/>
  </style:style>
  <style:style style:name="ShowRuby" style:family="text">
    <style:text-properties text:display="true"/>
  </style:style>
</office:styles>
<office:body>
  <office:text>
    <text:p>VisibleLead <text:span text:style-name="HiddenNamed"><text:span text:style-name="BoldNamed">NestedNamedHiddenSecret</text:span></text:span></text:p>
    <text:p text:style-name="HiddenPara">HiddenParaLead<text:ruby><text:ruby-base><text:span text:style-name="ShowRuby">VisibleRubyBase</text:span></text:ruby-base><text:ruby-text><text:span text:style-name="ShowRuby">VisibleRubyRt</text:span></text:ruby-text></text:ruby></text:p>
  </office:text>
</office:body>
</office:document>"#;
  let fodt_prepared = prepare_office_with_visuals(fodt, "cycle10.fodt", None, None).unwrap();
  let fodt_text = snapshot_plain_text(&fodt_prepared);
  assert!(fodt_text.contains("VisibleLead"), "{fodt_text}");
  assert!(fodt_text.contains("VisibleRubyBase"), "{fodt_text}");
  assert!(!fodt_text.contains("NestedNamedHiddenSecret"), "{fodt_text}");
  assert!(!fodt_text.contains("HiddenParaLead"), "{fodt_text}");

  // 3. RTF: `\shpgrp` with `fHidden=1` in `\shpinst` (F10-8), `\pict` inside `\fldinst` (F10-9),
  //    and non-displaying `SET`/`XE` `\fldrslt` (F10-10).
  let rtf = br"{\rtf1\ansi KeepRtf10{\shpgrp{\*\shpinst{\sp{\sn fHidden}{\sv 1}}}{\shp{\shprslt{\plain HiddenGroupChildSecret}}}}{\field{\*\fldinst SET secret 1}{\fldrslt RtfSetFieldSecret}}{\field{\*\fldinst XE secret}{\fldrslt RtfXeFieldSecret}}{\field{\*\fldinst HYPERLINK {\pict\pngblip 89504e470d0a1a0a0000000d49484452}}{\fldrslt LinkLabel}}}";
  let rtf_prepared = prepare_office_with_visuals(rtf, "cycle10.rtf", None, None).unwrap();
  let rtf_text = snapshot_plain_text(&rtf_prepared);
  assert!(rtf_text.contains("KeepRtf10"), "{rtf_text}");
  assert!(rtf_text.contains("LinkLabel"), "{rtf_text}");
  assert!(
    rtf_prepared.assets.is_empty(),
    "pict inside fldinst must not emit asset"
  );
  for redacted_marker in ["HiddenGroupChildSecret", "RtfSetFieldSecret", "RtfXeFieldSecret"] {
    assert!(
      !rtf_text.contains(redacted_marker),
      "leaked {redacted_marker}: {rtf_text}"
    );
  }
}

#[test]
fn cycle11_closes_spilled_nested_omml_odf_and_rtf_field_and_hidden_edge_leaks() {
  use std::io::Write as _;

  // 1. DOCX:
  //    - F11-1/S11-4: Display equation inside range-emitted `SET` field + trailing text.
  //    - F11-2/S11-5: Multi-paragraph spilled `PRIVATE` / `SET` field.
  //    - F11-3: Nested `<w:fldSimple w:instr="SET ...">` inside outer `REF` field result.
  //    - F11-4: `<w:fldSimple w:instr="SET ...">` inside OMML `<m:oMath>`.
  //    - F11-5: Visible `<m:r>` with non-vanished `w:rStyle` when `Normal` sets `w:vanish`.
  let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
  let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
  zip.start_file("[Content_Types].xml", opt).unwrap();
  zip
    .write_all(
      br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
</Types>"#,
    )
    .unwrap();
  zip.start_file("_rels/.rels", opt).unwrap();
  zip
    .write_all(
      br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
    )
    .unwrap();
  zip.start_file("word/_rels/document.xml.rels", opt).unwrap();
  zip
    .write_all(
      br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#,
    )
    .unwrap();
  zip.start_file("word/styles.xml", opt).unwrap();
  zip
    .write_all(
      br#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:style w:type="paragraph" w:default="1" w:styleId="Normal">
  <w:name w:val="Normal"/>
  <w:rPr><w:vanish/></w:rPr>
</w:style>
<w:style w:type="paragraph" w:styleId="VisiblePara">
  <w:name w:val="VisiblePara"/>
  <w:basedOn w:val="Normal"/>
  <w:rPr><w:vanish w:val="0"/></w:rPr>
</w:style>
<w:style w:type="character" w:styleId="BoldOnlyChar">
  <w:name w:val="BoldOnlyChar"/>
  <w:rPr><w:b/></w:rPr>
</w:style>
</w:styles>"#,
    )
    .unwrap();
  zip.start_file("word/document.xml", opt).unwrap();
  zip
    .write_all(
      br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">
<w:body>
  <w:p>
    <w:pPr><w:pStyle w:val="VisiblePara"/></w:pPr>
    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
    <w:r><w:instrText>SET eqSecret 1</w:instrText></w:r>
    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
    <w:ins w:id="1" w:author="A"><m:oMathPara><m:oMath><m:r><m:t>DisplayEqSecret11</m:t></m:r></m:oMath></m:oMathPara></w:ins>
    <w:r><w:t>AfterEqSecret11</w:t></w:r>
    <w:r><w:fldChar w:fldCharType="end"/></w:r>
    <w:r><w:t>VisibleAfterEq</w:t></w:r>
  </w:p>
  <w:p>
    <w:pPr><w:pStyle w:val="VisiblePara"/></w:pPr>
    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
    <w:r><w:instrText>PRIVATE</w:instrText></w:r>
    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
    <w:r><w:t>SpilledSecretP1</w:t></w:r>
  </w:p>
  <w:p>
    <w:pPr><w:pStyle w:val="VisiblePara"/></w:pPr>
    <w:r><w:t>SpilledSecretP2</w:t></w:r>
    <w:r><w:fldChar w:fldCharType="end"/></w:r>
    <w:r><w:t>VisibleAfterSpill</w:t></w:r>
  </w:p>
  <w:p>
    <w:pPr><w:pStyle w:val="VisiblePara"/></w:pPr>
    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
    <w:r><w:instrText>REF outerBookmark</w:instrText></w:r>
    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
    <w:r><w:t>OuterRefVisible </w:t></w:r>
    <w:fldSimple w:instr="SET inner 1"><w:r><w:t>NestedFldSimpleSecret</w:t></w:r></w:fldSimple>
    <w:r><w:fldChar w:fldCharType="end"/></w:r>
  </w:p>
  <w:p>
    <w:pPr><w:pStyle w:val="VisiblePara"/></w:pPr>
    <m:oMath>
      <m:r><w:rPr><w:rStyle w:val="BoldOnlyChar"/></w:rPr><m:t>VisibleMathBoldChar</m:t></m:r>
      <w:fldSimple w:instr="SET ommlSec 1"><m:r><m:t>OmmlFldSimpleSecret</m:t></m:r></w:fldSimple>
    </m:oMath>
  </w:p>
</w:body>
</w:document>"#,
    )
    .unwrap();
  let docx_bytes = zip.finish().unwrap().into_inner();
  let docx_prepared = prepare_office_with_visuals(&docx_bytes, "cycle11.docx", None, None).unwrap();
  let docx_text = snapshot_plain_text(&docx_prepared);
  for expected in [
    "VisibleAfterEq",
    "VisibleAfterSpill",
    "OuterRefVisible",
    "VisibleMathBoldChar",
  ] {
    assert!(docx_text.contains(expected), "missing {expected}: {docx_text}");
  }
  for redacted_marker in [
    "DisplayEqSecret11",
    "AfterEqSecret11",
    "SpilledSecretP1",
    "SpilledSecretP2",
    "NestedFldSimpleSecret",
    "OmmlFldSimpleSecret",
  ] {
    assert!(
      !docx_text.contains(redacted_marker),
      "leaked {redacted_marker}: {docx_text}"
    );
  }

  // 2. ODF:
  //    - F11-9/S11-8: `<text:variable-set text:display="none">` (including invalid-ident name)
  //      and `<text:user-field-get text:display="none">`.
  //    - F11-10: Visible named `<text:span>` wrapping styling-only named `<text:span>` inside
  //      hidden paragraph remains visible.
  //    - F11-11: `<text:date>` inside hidden `<text:section text:display="none">` is hidden.
  let fodt = br#"<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"
office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.text">
<office:styles>
  <style:style style:name="HiddenPara" style:family="paragraph">
    <style:text-properties text:display="none"/>
  </style:style>
  <style:style style:name="ShowNamed" style:family="text">
    <style:text-properties text:display="true"/>
  </style:style>
  <style:style style:name="BoldNamed" style:family="text">
    <style:text-properties fo:font-weight="bold"/>
  </style:style>
</office:styles>
<office:body>
  <office:text>
    <text:p>VisibleOdfLead <text:variable-set text:name="My Secret Var" text:display="none">VarSetSecret11</text:variable-set><text:user-field-get text:name="u1" text:display="none">UserFieldSecret11</text:user-field-get></text:p>
    <text:p text:style-name="HiddenPara">HiddenLead11<text:span text:style-name="ShowNamed"><text:span text:style-name="BoldNamed">VisibleNestedSpan11</text:span></text:span></text:p>
    <text:section text:name="HideDateSec" text:display="none">
      <text:p><text:date>HiddenSectionDateSecret11</text:date></text:p>
    </text:section>
  </office:text>
</office:body>
</office:document>"#;
  let fodt_prepared = prepare_office_with_visuals(fodt, "cycle11.fodt", None, None).unwrap();
  let fodt_text = snapshot_plain_text(&fodt_prepared);
  assert!(fodt_text.contains("VisibleOdfLead"), "{fodt_text}");
  assert!(fodt_text.contains("VisibleNestedSpan11"), "{fodt_text}");
  for redacted_marker in [
    "VarSetSecret11",
    "UserFieldSecret11",
    "HiddenLead11",
    "HiddenSectionDateSecret11",
  ] {
    assert!(
      !fodt_text.contains(redacted_marker),
      "leaked {redacted_marker}: {fodt_text}"
    );
  }

  // 3. RTF:
  //    - S11-7: `\fldpriv` and leading-whitespace-padded `\fldinst` suppress `\fldrslt`.
  //    - F11-12: `{\*\annotation}`, `{\footnote}`, and `\chpgn` inside hidden `\shpgrp` do not leak.
  let ws_pad = " ".repeat(70_000);
  let rtf = format!(
    r"{{\rtf1\ansi KeepRtf11{{\field\fldpriv{{\*\fldinst PRIVDATA}}{{\fldrslt RtfFldPrivSecret11}}}}{{\field{{\*\fldinst {ws_pad}SET padded 1}}{{\fldrslt RtfPaddedSetSecret11}}}}{{\shpgrp{{\*\shpinst{{\sp{{\sn fHidden}}{{\sv 1}}}}}}{{\shp{{\*\shpinst{{\sp{{\sn shapeType}}{{\sv 202}}}}{{\shptxt HiddenNoteAnchor{{\footnote HiddenShapeFootnoteSecret11}}{{\*\annotation HiddenShapeCommentSecret11}}\chpgn}}}}}}}}}}"
  );
  let rtf_prepared = prepare_office_with_visuals(rtf.as_bytes(), "cycle11.rtf", None, None).unwrap();
  let rtf_text = snapshot_plain_text(&rtf_prepared);
  assert!(rtf_text.contains("KeepRtf11"), "{rtf_text}");
  for redacted_marker in [
    "RtfFldPrivSecret11",
    "RtfPaddedSetSecret11",
    "HiddenNoteAnchor",
    "HiddenShapeFootnoteSecret11",
    "HiddenShapeCommentSecret11",
  ] {
    assert!(
      !rtf_text.contains(redacted_marker),
      "leaked {redacted_marker}: {rtf_text}"
    );
  }
}

#[test]
fn docx_fidelity_preserves_colors_code_alignment_table_shading_and_callouts() {
  use wordcraft_doc::props::{Align, Border, Borders, Rgb, TextColor};
  use wordcraft_doc::{Cell, CharProps, Document, Paragraph, Row, Table, para_block};

  // 1. Word -> Myoxus: foreground colors, inline monospace code, alignments,
  //    table cell shading & column alignment, and 1x1 shaded left-border callout box.
  let mut doc = Document::new();
  doc.body.clear();

  let mut rich = Paragraph::new();
  rich
    .insert_text(
      0,
      "RedText ",
      &CharProps {
        color: Some(TextColor::Rgb(Rgb(198, 34, 34))),
        ..Default::default()
      },
    )
    .unwrap();
  rich
    .insert_text(
      rich.text.len(),
      "CustomHex ",
      &CharProps {
        color: Some(TextColor::Rgb(Rgb(18, 52, 86))),
        ..Default::default()
      },
    )
    .unwrap();
  rich
    .insert_text(
      rich.text.len(),
      "WhiteOnDark ",
      &CharProps {
        color: Some(TextColor::Rgb(Rgb(255, 255, 255))),
        shading: Some(Rgb(31, 58, 82)),
        ..Default::default()
      },
    )
    .unwrap();
  rich
    .insert_text(
      rich.text.len(),
      "inline_fn()",
      &CharProps {
        font: Some("Consolas".into()),
        shading: Some(Rgb(228, 228, 231)),
        ..Default::default()
      },
    )
    .unwrap();
  rich.props.align = Some(Align::Center);
  doc.body.push(para_block(rich));

  let mut cell_hdr = Cell::empty();
  cell_hdr.props.shading = Some(Rgb(31, 58, 82));
  let mut p_hdr = Paragraph::with_text(
    "Header",
    CharProps {
      color: Some(TextColor::Rgb(Rgb(255, 255, 255))),
      bold: Some(true),
      ..Default::default()
    },
  );
  p_hdr.props.align = Some(Align::Right);
  cell_hdr.blocks = vec![para_block(p_hdr)];

  let mut cell_val = Cell::empty();
  cell_val.props.shading = Some(Rgb(225, 250, 177));
  let mut p_val = Paragraph::with_text("Done", CharProps::default());
  p_val.props.align = Some(Align::Right);
  cell_val.blocks = vec![para_block(p_val)];

  let mut data_table = Table {
    grid: vec![200.0],
    ..Default::default()
  };
  let mut header_row = Row {
    cells: vec![cell_hdr],
    ..Default::default()
  };
  header_row.props.header = true;
  data_table.rows.push(header_row);
  data_table.rows.push(Row {
    cells: vec![cell_val],
    ..Default::default()
  });
  doc.body.push(Arc::new(wordcraft_doc::Block::Table(data_table)));

  // Word 1x1 shaded left-border callout box -> native yellow callout.
  let mut box_cell = Cell::empty();
  box_cell.props.shading = Some(Rgb(254, 243, 161));
  box_cell.blocks = vec![
    para_block(Paragraph::with_text(
      "Word Box Header",
      CharProps {
        bold: Some(true),
        ..Default::default()
      },
    )),
    para_block(Paragraph::with_text("Word Box Body", CharProps::default())),
  ];
  let mut box_table = Table {
    grid: vec![400.0],
    ..Default::default()
  };
  box_table.props.borders = Some(Borders {
    left: Some(Border {
      color: Some(Rgb(182, 124, 4)),
      ..Border::single(2.5)
    }),
    top: Some(Border::default()),
    right: Some(Border::default()),
    bottom: Some(Border::default()),
    ..Default::default()
  });
  box_table.rows.push(Row {
    cells: vec![box_cell],
    ..Default::default()
  });
  doc.body.push(Arc::new(wordcraft_doc::Block::Table(box_table)));

  let bytes = wordcraft_docx::write(&doc).unwrap();
  let imported = prepare_docx(&bytes, "fidelity.docx").unwrap();
  let native = yjs::native_snapshot::document_to_export_snapshot(&imported.snapshot, "fidelity", "Fidelity").unwrap();
  let native_json = serde_json::to_string(&native).unwrap();
  assert!(
    native_json.contains("var(--myoxus-text-highlight-foreground-red)"),
    "canonical red text color must import as semantic token: {native_json}"
  );
  assert!(
    native_json.contains("#123456"),
    "custom foreground hex color must survive import: {native_json}"
  );
  assert!(
    native_json.contains("#ffffff"),
    "white text on dark background must survive import: {native_json}"
  );
  assert!(
    native_json.contains(r#""code":true"#),
    "monospace inline code must import as native code mark: {native_json}"
  );
  assert!(
    native_json.contains(r#""textAlign":"center""#),
    "centered paragraph alignment must survive import: {native_json}"
  );
  assert!(
    native_json.contains(r#""textAlign":"right""#),
    "table column right alignment must survive import: {native_json}"
  );
  assert!(
    native_json.contains("#1F3A52") && native_json.contains("--myoxus-text-highlight-green"),
    "table cell shadings must survive import: {native_json}"
  );
  assert!(
    native_json.contains(r#""flavour":"myoxus:callout""#) && native_json.contains(r#""backgroundColorName":"yellow""#),
    "Word 1x1 shaded left-border callout box must promote to yellow native callout: {native_json}"
  );

  // 2. Myoxus -> Word -> Myoxus: Callout outline appearance + default kind title + neon-orange marker.
  let mut builder = YjsDocumentBuilder::new("Roundtrip Fidelity");
  let mut orange_marker = YjsTextSegment::plain("OrangeMarker");
  orange_marker.background = Some("var(--myoxus-sem-text-marker-orange)".into());
  builder.push_paragraph(&[orange_marker]);
  let outline_id = builder.push_callout_under("info", "", false, true, None);
  builder.set_callout_presentation(&outline_id, Some("purple"), Some("outline"));
  builder.set_container_body(&outline_id, &[YjsTextSegment::plain("Outline body")]);
  let exported = super::export::encode_test_snapshot(&builder.encode(), &[]);
  let word = wordcraft_docx::read(&exported.bytes).unwrap();
  let frame = word
    .body
    .iter()
    .find_map(|block| match &**block {
      wordcraft_doc::Block::Table(t) if t.props.style.as_deref() == Some(CALLOUT_FRAME_STYLE) => Some(t),
      _ => None,
    })
    .expect("exported outline callout frame");
  let borders = frame.props.borders.expect("outline borders");
  assert!(
    borders.top.is_some_and(|b| b.is_visible())
      && borders.right.is_some_and(|b| b.is_visible())
      && borders.bottom.is_some_and(|b| b.is_visible())
      && borders.left.is_some_and(|b| b.is_visible()),
    "outline callout must export 4 visible borders"
  );
  assert!(
    frame.rows[0].cells[0].props.shading.is_none(),
    "outline callout must not fill cell with soft shading"
  );
  let header_text = match &*frame.rows[0].cells[0].blocks[0] {
    wordcraft_doc::Block::Para(p) => p.final_text(),
    _ => panic!("expected callout header paragraph"),
  };
  assert!(
    header_text.contains("Info"),
    "typed callout without custom title must export default kind title: {header_text}"
  );

  let reimported = prepare_docx(&exported.bytes, "roundtrip.docx").unwrap();
  let reimported_native =
    yjs::native_snapshot::document_to_export_snapshot(&reimported.snapshot, "roundtrip", "Roundtrip").unwrap();
  let reimported_json = serde_json::to_string(&reimported_native).unwrap();
  assert!(
    reimported_json.contains("var(--myoxus-sem-text-marker-orange)"),
    "neon-orange must round-trip losslessly: {reimported_json}"
  );
  assert!(
    reimported_json.contains(r#""appearance":"outline""#),
    "outline callout appearance must round-trip: {reimported_json}"
  );
  assert!(
    reimported_json.contains(r#""type":"info""#),
    "typed callout kind must round-trip without falling back to note: {reimported_json}"
  );

  // 3. LowerRoman endnote round-trip (Word default endnote numbering -> Myoxus -> Word -> Myoxus).
  let mut roman_builder = YjsDocumentBuilder::new("Roman Endnotes");
  let end_id = roman_builder.reserve_footnote_definition("en1");
  let mut anchor = YjsTextSegment::plain(" ");
  anchor.footnote = Some(serde_json::json!({ "label": "en1", "definitionId": end_id }));
  roman_builder.push_paragraph(&[YjsTextSegment::plain("Body text"), anchor]);
  roman_builder
    .begin_footnote_body(&end_id, yjs::footnote::FootnotePlacement::Endnote)
    .unwrap();
  roman_builder.set_footnote_number_style(&end_id, yjs::footnote::EndnoteNumberStyle::LowerRoman);
  roman_builder.push_paragraph(&[YjsTextSegment::plain("Roman endnote body")]);
  roman_builder.end_footnote_body();
  let roman_exported = super::export::encode_test_snapshot(&roman_builder.encode(), &[]);
  let roman_word = wordcraft_docx::read(&roman_exported.bytes).unwrap();
  assert_eq!(
    roman_word.settings.endnote_format,
    wordcraft_doc::section::NumFormat::LowerRoman,
    "lower-roman endnote must export with Word LowerRoman setting"
  );
  assert_eq!(
    roman_word.last_section.endnote_pr.num_fmt,
    Some(wordcraft_doc::section::NumFormat::LowerRoman),
    "lower-roman endnote must export with section LowerRoman format"
  );
  let roman_reimported = prepare_docx(&roman_exported.bytes, "roman-endnotes.docx").unwrap();
  assert!(
    !roman_reimported
      .warnings
      .iter()
      .any(|w| w.code == "note_numbering_normalized"),
    "LowerRoman endnotes must import without note_numbering_normalized warning: {:?}",
    roman_reimported.warnings
  );
  let roman_native =
    yjs::native_snapshot::document_to_export_snapshot(&roman_reimported.snapshot, "roman", "Roman").unwrap();
  let roman_json = serde_json::to_string(&roman_native).unwrap();
  assert!(
    roman_json.contains(r#""numberStyle":"lower-roman""#),
    "lower-roman endnote style must survive DOCX roundtrip: {roman_json}"
  );

  // 4. Block 1 fidelity: strip COLUMN_BREAK/PAGE_BREAK + multi_column_normalized,
  //    superscript/subscript roundtrip, selective fontSize (8pt/20pt kept, 11pt default omitted),
  //    w:caps uppercase, and 3-cycle custom-title callout idempotency (zero icon accumulation).
  let mut b1_doc = wordcraft_doc::Document::new();
  Arc::make_mut(&mut b1_doc.styles).default_chr.size = Some(11.0);
  b1_doc.last_section.columns.count = 2;

  let mut script_para = Paragraph::with_text("H", CharProps::default());
  script_para
    .insert_text(
      script_para.text.len(),
      "2",
      &CharProps {
        vert_align: Some(wordcraft_doc::props::VertAlign::Subscript),
        ..Default::default()
      },
    )
    .unwrap();
  script_para
    .insert_text(script_para.text.len(), "O und 10", &CharProps::default())
    .unwrap();
  script_para
    .insert_text(
      script_para.text.len(),
      "6",
      &CharProps {
        vert_align: Some(wordcraft_doc::props::VertAlign::Superscript),
        ..Default::default()
      },
    )
    .unwrap();
  script_para
    .insert_text(script_para.text.len(), " ", &CharProps::default())
    .unwrap();
  script_para
    .insert_text(
      script_para.text.len(),
      "klein",
      &CharProps {
        size: Some(8.0),
        ..Default::default()
      },
    )
    .unwrap();
  script_para
    .insert_text(
      script_para.text.len(),
      " standard ",
      &CharProps {
        size: Some(11.0),
        ..Default::default()
      },
    )
    .unwrap();
  script_para
    .insert_text(
      script_para.text.len(),
      "groß",
      &CharProps {
        size: Some(20.0),
        ..Default::default()
      },
    )
    .unwrap();
  script_para
    .insert_text(
      script_para.text.len(),
      " all caps",
      &CharProps {
        caps: Some(true),
        ..Default::default()
      },
    )
    .unwrap();
  let break_str = format!("Spalte 1{}", wordcraft_doc::para::COLUMN_BREAK);
  let col_para = Paragraph::with_text(&break_str, CharProps::default());
  let mut heading_para = Paragraph::with_text(
    "Überschrift 18pt",
    CharProps {
      size: Some(18.0),
      ..Default::default()
    },
  )
  .styled("Heading1");
  heading_para.props.outline_level = Some(0);
  b1_doc.body.push(Arc::new(wordcraft_doc::Block::Para(heading_para)));
  b1_doc.body.push(Arc::new(wordcraft_doc::Block::Para(script_para)));
  b1_doc.body.push(Arc::new(wordcraft_doc::Block::Para(col_para)));
  let b1_bytes = wordcraft_docx::write(&b1_doc).unwrap();
  let b1_imp = prepare_docx(&b1_bytes, "block1.docx").unwrap();
  assert!(
    b1_imp.warnings.iter().any(|w| w.code == "multi_column_normalized"),
    "multi-column DOCX must emit multi_column_normalized: {:?}",
    b1_imp.warnings
  );
  let b1_native = yjs::native_snapshot::document_to_export_snapshot(&b1_imp.snapshot, "b1", "B1").unwrap();
  let b1_json = serde_json::to_string(&b1_native).unwrap();
  assert!(
    !b1_json.contains(r"\u000e") && !b1_json.contains(wordcraft_doc::para::COLUMN_BREAK),
    "COLUMN_BREAK control char must be stripped: {b1_json}"
  );
  assert!(
    b1_json.contains(r#""subscript":true"#) && b1_json.contains(r#""superscript":true"#),
    "sub/sup marks must be imported: {b1_json}"
  );
  assert!(
    b1_json.contains(r#""fontSize":11"#) && b1_json.contains(r#""fontSize":27"#),
    "selective 8pt (11px) and 20pt (27px) sizes must be preserved: {b1_json}"
  );
  assert!(
    !b1_json.contains(r#""fontSize":15"#) && !b1_json.contains(r#""fontSize":24"#),
    "11pt body default and Heading1 18pt must not receive inline fontSize: {b1_json}"
  );
  assert!(
    b1_json.contains("ALL CAPS"),
    "w:caps must materialize uppercase text: {b1_json}"
  );

  // Roundtrip export -> reimport must keep sub/sup and selective font sizes intact.
  let b1_exp = super::export::encode_test_snapshot(&b1_imp.snapshot, &[]);
  let b1_reimp = prepare_docx(&b1_exp.bytes, "block1-c2.docx").unwrap();
  let b1_reimp_native = yjs::native_snapshot::document_to_export_snapshot(&b1_reimp.snapshot, "b1c2", "B1C2").unwrap();
  let b1_reimp_json = serde_json::to_string(&b1_reimp_native).unwrap();
  assert!(
    b1_reimp_json.contains(r#""subscript":true"#)
      && b1_reimp_json.contains(r#""superscript":true"#)
      && b1_reimp_json.contains(r#""fontSize":11"#)
      && b1_reimp_json.contains(r#""fontSize":27"#),
    "sub/sup and selective font sizes must survive export -> reimport: {b1_reimp_json}"
  );

  // 3-cycle custom-title callout idempotency: zero icon accumulation.
  let mut callout_builder = YjsDocumentBuilder::new("Callout Cycles");
  let cid = callout_builder.push_callout_under("note", "Wichtiger Prüfpunkt", false, true, None);
  callout_builder.set_callout_presentation(&cid, Some("yellow"), Some("soft"));
  let outer = callout_builder.enter_content_parent(cid);
  callout_builder.push_paragraph(&[YjsTextSegment::plain("Inhalt der Box")]);
  callout_builder.restore_content_parent(outer);
  let mut snap = callout_builder.encode();
  for cycle in 1..=3 {
    let exp = super::export::encode_test_snapshot(&snap, &[]);
    let imp = prepare_docx(&exp.bytes, &format!("callout-c{cycle}.docx")).unwrap();
    let native = yjs::native_snapshot::document_to_export_snapshot(&imp.snapshot, "cc", "CC").unwrap();
    let json = serde_json::to_string(&native).unwrap();
    assert!(
      json.contains(r#""title":{"$virgultum:internal:text$":true,"delta":[{"insert":"Wichtiger Prüfpunkt"}]}"#)
        && !json.contains("💡 Wichtiger"),
      "cycle {cycle} must keep custom callout title clean without accumulating icon: {json}"
    );
    snap = imp.snapshot;
  }
}
