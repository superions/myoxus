// SPDX-License-Identifier: AGPL-3.0-or-later
//! Unit tests for Yjs materialization, templates, root docs, snapshots, references, and builder.

use super::legacy_database::block_prop_string;
use super::workspace_root::workspace_label_child;
use super::*;
use std::sync::Arc;
use yrs::updates::encoder::Encode;
use yrs::{GetString, StateVector, Text};

#[test]
fn yrs_selective_undo_clear_preserves_other_stack_and_reports_actual_changes() {
  use std::sync::{Arc, Mutex};
  use yrs::{Doc, GetString, Text, Transact, UndoManager};

  for (clear_undo, clear_redo) in [(true, false), (false, true), (true, true)] {
    let doc = Doc::new();
    let text = doc.get_or_insert_text("text");
    let mut undo = UndoManager::new();
    undo.expand_scope(&doc, &text);
    text.insert(&mut doc.transact_mut(), 0, "a");
    undo.reset();
    text.insert(&mut doc.transact_mut(), 1, "b");
    assert!(undo.undo_blocking());
    assert!(undo.can_undo() && undo.can_redo());
    let events = Arc::new(Mutex::new(Vec::new()));
    let observed = events.clone();
    undo.observe_stack_cleared("selective-clear-regression", move |event| {
      observed
        .lock()
        .unwrap()
        .push((event.undo_stack_cleared, event.redo_stack_cleared));
    });
    for _ in 0..2 {
      match (clear_undo, clear_redo) {
        (true, false) => undo.clear_undo(),
        (false, true) => undo.clear_redo(),
        _ => undo.clear_all(),
      }
      assert_eq!(undo.can_undo(), !clear_undo);
      assert_eq!(undo.can_redo(), !clear_redo);
      assert_eq!(text.get_string(&doc.transact()), "a");
      assert_eq!(*events.lock().unwrap(), vec![(clear_undo, clear_redo)]);
    }
    if !clear_undo {
      assert!(undo.undo_blocking());
      assert_eq!(text.get_string(&doc.transact()), "");
    } else if !clear_redo {
      assert!(undo.redo_blocking());
      assert_eq!(text.get_string(&doc.transact()), "ab");
    }
  }
}

fn valid_text_update() -> Vec<u8> {
  let doc = Doc::new();
  let text = doc.get_or_insert_text("body");
  let mut txn = doc.transact_mut();
  text.insert(&mut txn, 0, "incremental content");
  txn.encode_update_v1()
}

fn incremental_update_without_its_predecessor() -> Vec<u8> {
  let doc = Doc::new();
  let text = doc.get_or_insert_text("body");
  {
    let mut txn = doc.transact_mut();
    text.insert(&mut txn, 0, "predecessor");
  }
  let mut txn = doc.transact_mut();
  text.insert(&mut txn, 10, " successor");
  txn.encode_update_v1()
}

#[test]
fn validate_update_v1_accepts_structurally_valid_incremental_update() {
  let update = valid_text_update();
  assert!(validate_update_v1(&update).is_ok());
}

#[test]
fn decode_only_accepts_update_with_missing_dependencies() {
  // Decoder-only validation must not require a receiving document or an
  // already-present CRDT state vector. A valid update remains admissible for
  // a client that is still synchronizing its missing structs.
  let update = incremental_update_without_its_predecessor();
  assert!(validate_update_v1(&update).is_ok());
}

#[test]
fn materialize_diff_applies_ordered_updates_once_and_returns_incremental_tail() {
  let source = Doc::new();
  let text = source.get_or_insert_text("body");
  {
    let mut txn = source.transact_mut();
    text.insert(&mut txn, 0, "base");
  }
  let snapshot = source.transact().encode_state_as_update_v1(&StateVector::default());
  let client_state = source.transact().state_vector().encode_v1();
  let before = source.transact().state_vector();
  {
    let mut txn = source.transact_mut();
    text.insert(&mut txn, 4, " tail");
  }
  let tail = source.transact().encode_state_as_update_v1(&before);

  let result =
    materialize_diff_v1([&snapshot, &tail], Some(&client_state), 1024, || false).expect("ordered materialization");
  assert_eq!(result.update_count, 2);
  assert_eq!(result.input_bytes, snapshot.len() + tail.len());
  assert!(result.missing.len() < snapshot.len() + tail.len());

  let client = Doc::new();
  let client_text = client.get_or_insert_text("body");
  let mut txn = client.transact_mut();
  txn
    .apply_update(Update::decode_v1(&snapshot).expect("decode snapshot"))
    .expect("apply snapshot");
  txn
    .apply_update(Update::decode_v1(&result.missing).expect("decode tail"))
    .expect("apply tail");
  drop(txn);
  assert_eq!(client_text.get_string(&client.transact()), "base tail");
}

#[test]
fn materialize_diff_fails_closed_for_state_size_and_cancellation() {
  let update = valid_text_update();
  assert_eq!(
    materialize_diff_v1([&update], Some(&[0xff]), usize::MAX, || false),
    Err(YjsDiffMaterializationError::InvalidStateVector)
  );
  assert_eq!(
    materialize_diff_v1([&update], None, update.len() - 1, || false),
    Err(YjsDiffMaterializationError::InputTooLarge)
  );
  assert_eq!(
    materialize_diff_v1([&update], None, usize::MAX, || true),
    Err(YjsDiffMaterializationError::Cancelled)
  );
}

#[test]
fn candidate_classification_preserves_new_structs_with_equal_visible_text() {
  let existing = valid_text_update();
  let candidate = valid_text_update();
  let result = materialize_candidate_v1(
    [&existing],
    decode_update_v1(&candidate).expect("decode candidate"),
    usize::MAX,
    || false,
  )
  .expect("classify candidate");

  assert!(result.has_new_structs, "new client clocks are durable CRDT information");
  assert!(!result.is_crdt_noop());
  assert!(result.state_vector.is_some());
}

#[test]
fn candidate_classification_rejects_reencoded_known_structs_and_repeated_delete_set() {
  let source = Doc::new();
  let text = source.get_or_insert_text("body");
  let insert = {
    let mut txn = source.transact_mut();
    text.insert(&mut txn, 0, "temporary");
    txn.encode_update_v1()
  };
  let delete = {
    let mut txn = source.transact_mut();
    text.remove_range(&mut txn, 0, 9);
    txn.encode_update_v1()
  };
  let known_state = source.transact().state_vector().encode_v1();
  let known_insert = decode_update_v1(&insert).expect("decode known insert");
  assert_eq!(
    known_insert
      .classify_struct_clocks(&known_state)
      .expect("classify known clocks"),
    YjsStructClockNovelty::None
  );

  let result = materialize_candidate_v1(
    [&insert, &delete],
    decode_update_v1(&delete).expect("decode repeated delete"),
    usize::MAX,
    || false,
  )
  .expect("classify repeated delete");
  assert!(!result.has_new_structs);
  assert!(!result.canonical_changed);
  assert!(result.is_crdt_noop());
}

#[test]
fn candidate_classification_keeps_discontinuous_structs_reconstructable() {
  let candidate = incremental_update_without_its_predecessor();
  let decoded = decode_update_v1(&candidate).expect("decode incremental candidate");
  assert_eq!(
    decoded
      .classify_struct_clocks(&StateVector::default().encode_v1())
      .expect("classify clocks"),
    YjsStructClockNovelty::Discontinuous
  );

  let result = materialize_candidate_v1(std::iter::empty::<&[u8]>(), decoded, usize::MAX, || false)
    .expect("materialize pending candidate");
  assert!(result.has_new_structs);
  assert!(!result.is_crdt_noop());
  assert_eq!(result.state_vector, None);
}

#[tokio::test]
async fn guarded_decoder_retains_one_decode_across_fast_and_materialized_plans() {
  let semaphore = Arc::new(tokio::sync::Semaphore::new(1));
  let payload = valid_text_update();
  let permit = semaphore.clone().acquire_owned().await.expect("decoder permit");
  let (_payload, guarded) = decode_update_v1_guarded(payload, permit).await.expect("guarded decode");
  // Permit must be released immediately after wire decode so DB lock waits
  // inside push_update never hold global decoder slots.
  assert_eq!(
    semaphore.available_permits(),
    1,
    "initial decode permit must be released before classification/DB locking"
  );
  let mut session = guarded
    .classify(Some(empty_state_vector_v1()), usize::MAX)
    .expect("start fast classification");
  let YjsCandidatePlan::Complete(fast) = session.plan().await.expect("fast plan") else {
    panic!("new contiguous structs must not materialize persisted state");
  };
  assert_eq!(
    semaphore.available_permits(),
    1,
    "fast path must not hold decoder permit"
  );
  assert!(!fast.is_crdt_noop);
  assert!(fast.state_vector.is_some());

  let source = Doc::new();
  let text = source.get_or_insert_text("body");
  let insert = {
    let mut txn = source.transact_mut();
    text.insert(&mut txn, 0, "delete me");
    txn.encode_update_v1()
  };
  let state_after_insert = source.transact().state_vector().encode_v1();
  let delete = {
    let mut txn = source.transact_mut();
    text.remove_range(&mut txn, 0, 9);
    txn.encode_update_v1()
  };
  let permit = semaphore.clone().acquire_owned().await.expect("decoder permit");
  let (_payload, guarded) = decode_update_v1_guarded(delete, permit)
    .await
    .expect("guarded delete decode");
  assert_eq!(semaphore.available_permits(), 1);
  let mut session = guarded
    .classify(Some(state_after_insert), usize::MAX)
    .expect("start delete classification");
  assert_eq!(
    session.plan().await.expect("delete plan"),
    YjsCandidatePlan::Materialize
  );
  assert_eq!(
    semaphore.available_permits(),
    0,
    "slow-path materialization must hold a decoder permit until finished"
  );
  session.send_update(insert).await.expect("stream current state");
  let materialized = session.finish().await.expect("materialized delete");
  assert_eq!(semaphore.available_permits(), 1, "permit must be released on finish");
  assert!(!materialized.is_crdt_noop);
  assert!(materialized.state_vector.is_some());
}

#[test]
fn validate_update_v1_rejects_malformed_wire_data_without_detail() {
  fn assert_send_sync<T: Send + Sync>() {}
  assert_send_sync::<DecodedYjsUpdate>();
  assert_send_sync::<ValidatedYjsUpdate>();

  let error = validate_update_v1(&[0xff]).expect_err("malformed bytes must be rejected");
  assert_eq!(error.to_string(), "invalid Yjs v1 update");

  let mut trailing = valid_text_update();
  trailing.push(0x00);
  let error = validate_update_v1(&trailing).expect_err("trailing bytes must be rejected at ingress");
  assert_eq!(error.to_string(), "invalid Yjs v1 update");
}

#[test]
fn row_reference_copy_is_atomic_and_static_projection_is_opaque() {
  let original = DatabaseRowReference {
    workspace_id: Uuid::new_v4(),
    database_id: Uuid::new_v4(),
    row_id: Uuid::new_v4(),
  };
  let target = DatabaseRowReference {
    workspace_id: Uuid::new_v4(),
    database_id: Uuid::new_v4(),
    row_id: Uuid::new_v4(),
  };
  let props = serde_json::json!({"serverWorkspaceId": original.workspace_id, "serverDatabaseId": original.database_id,
    "serverRowId": original.row_id, "title": "Private cached title", "cells": {"secret":"Private table payload"}})
  .as_object()
  .unwrap()
  .clone();
  let mut blocks = vec![
    PortableSnapshotBlock {
      id: "page".into(),
      flavour: "myoxus:page".into(),
      version: None,
      props: serde_json::Map::new(),
      children: vec!["note".into()],
    },
    PortableSnapshotBlock {
      id: "note".into(),
      flavour: "myoxus:note".into(),
      version: None,
      props: serde_json::Map::new(),
      children: vec!["reference".into()],
    },
    PortableSnapshotBlock {
      id: "reference".into(),
      flavour: "myoxus:database".into(),
      version: None,
      props,
      children: vec!["private-child".into()],
    },
    PortableSnapshotBlock {
      id: "private-child".into(),
      flavour: "myoxus:paragraph".into(),
      version: None,
      props: serde_json::json!({"text":"Private nested content"})
        .as_object()
        .unwrap()
        .clone(),
      children: Vec::new(),
    },
  ];
  blocks[2].children.push("private-note".into());
  blocks.push(PortableSnapshotBlock {
    id: "private-note".into(),
    flavour: "myoxus:footnote-definition".into(),
    version: None,
    props: serde_json::json!({"label":"private-label","placement":"endnote"})
      .as_object()
      .unwrap()
      .clone(),
    children: vec!["private-footer".into()],
  });
  blocks.push(PortableSnapshotBlock {
    id: "private-footer".into(),
    flavour: "myoxus:paragraph".into(),
    version: None,
    props: serde_json::json!({"text":"Private footer content"})
      .as_object()
      .unwrap()
      .clone(),
    children: Vec::new(),
  });
  let with_private_citation = |update: Vec<u8>| {
    let native = Doc::new();
    let maps = native.get_or_insert_map("blocks");
    let mut txn = native.transact_mut();
    txn.apply_update(Update::decode_v1(&update).unwrap()).unwrap();
    for id in ["reference", "private-child"] {
      let Some(yrs::Out::YMap(block)) = maps.get(&txn, id) else {
        panic!("citation block")
      };
      let text = block.insert(&mut txn, "prop:privateCitation", yrs::TextPrelim::new("Secret"));
      let payload = json_to_yjs_any(&serde_json::json!({"label":format!("private-{id}"),"reference":{"type":"url","url":"https://private.invalid/citation","title":"Private citation title"}})).unwrap();
      text.format(&mut txn, 0, 6, Attrs::from([(Arc::from("footnote"), payload)]));
    }
    txn.encode_state_as_update_v1(&StateVector::default())
  };
  let source = with_private_citation(snapshot_blocks_to_yjs(&blocks).unwrap());
  let mappings = vec![(original.clone(), target.clone())];
  let rewritten = rewrite_database_row_references(&source, &mappings, 820341).unwrap();
  let inspect = |bytes: &[u8]| {
    let doc = Doc::new();
    let map = doc.get_or_insert_map("blocks");
    let mut txn = doc.transact_mut();
    txn.apply_update(Update::decode_v1(bytes).unwrap()).unwrap();
    let yrs::Out::YMap(block) = map.get(&txn, "reference").unwrap() else {
      panic!("reference")
    };
    ["serverWorkspaceId", "serverDatabaseId", "serverRowId"].map(|key| block_prop_string(&block, &txn, key).unwrap())
  };
  assert_eq!(
    inspect(&rewritten.full_state),
    [
      target.workspace_id.to_string(),
      target.database_id.to_string(),
      target.row_id.to_string()
    ]
  );
  let reconstructed = merge_updates(vec![source.clone(), rewritten.incremental_update]).unwrap();
  assert_eq!(inspect(&reconstructed), inspect(&rewritten.full_state));
  assert_eq!(
    rewrite_database_row_references(&source, &[], 820342)
      .unwrap()
      .full_state,
    source,
    "no admitted Database means original scope"
  );
  let unchanged = rewrite_database_row_references(&source, &[(original.clone(), original.clone())], 820344).unwrap();
  assert!(
    unchanged.incremental_update.is_empty(),
    "identity mapping is a genuine no-op"
  );
  assert_eq!(
    unchanged.full_state, source,
    "a no-op preserves the exact original stream bytes"
  );
  blocks[2]
    .props
    .insert("serverViewId".into(), serde_json::json!(Uuid::new_v4()));
  let invalid = snapshot_blocks_to_yjs(&blocks).unwrap();
  let invalid_result = rewrite_database_row_references(&invalid, &mappings, 820343).unwrap();
  assert!(
    invalid_result.incremental_update.is_empty(),
    "nonempty mappings cannot manufacture a delta for an invalid Row+View"
  );
  assert_eq!(invalid_result.full_state, invalid);
  assert_eq!(
    inspect(&invalid_result.full_state),
    inspect(&invalid),
    "Row+View must remain unavailable, never repaired by copy"
  );
  let export = extract_text_from_yjs(&source).unwrap();
  assert!(
    export.citations.is_empty(),
    "opaque properties do not allocate citations"
  );
  let markdown = export.markdown;
  assert!(markdown.contains("Target unavailable"));
  for redacted_marker in [
    "Private cached title",
    "Private table payload",
    "Private nested content",
    "Private footer content",
    "Private citation title",
    "private.invalid",
  ] {
    assert!(!markdown.contains(redacted_marker), "{redacted_marker}");
  }
  blocks.remove(0);
  let rootless = with_private_citation(snapshot_blocks_to_yjs(&blocks).unwrap());
  let rootless_export = extract_text_from_yjs(&rootless).unwrap();
  assert!(rootless_export.citations.is_empty());
  let rootless_markdown = rootless_export.markdown;
  assert!(rootless_markdown.contains("Target unavailable"));
  assert!(!rootless_markdown.contains("Private nested content"));
  assert!(!rootless_markdown.contains("Private footer content"));
  assert!(!rootless_markdown.contains("Private citation title"));
  assert!(!rootless_markdown.contains("private.invalid"));
  assert!(
    extract_legacy_database_blocks(&source).unwrap().is_empty(),
    "a Row reference must not create a legacy Database"
  );
}

fn linked_page_attrs(page_id: &str) -> Attrs {
  let mut payload: HashMap<String, Any> = HashMap::new();
  payload.insert("type".to_string(), Any::String(Arc::from("LinkedPage")));
  payload.insert("pageId".to_string(), Any::String(Arc::from(page_id.to_string())));
  payload.insert("mode".to_string(), Any::String(Arc::from("page")));
  payload.insert(
    "blockIds".to_string(),
    Any::Array(vec![Any::String(Arc::from("block-a"))].into()),
  );
  payload.insert("xywh".to_string(), Any::String(Arc::from("[0,0,100,80]")));
  Attrs::from([(Arc::from("reference"), Any::Map(Arc::new(payload)))])
}

fn document_graph_test_update(build: impl FnOnce(&mut yrs::TransactionMut<'_>, &yrs::MapRef)) -> Vec<u8> {
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  let mut txn = doc.transact_mut();
  build(&mut txn, &blocks);
  txn.encode_update_v1()
}

fn insert_page_with_note(txn: &mut yrs::TransactionMut<'_>, blocks: &yrs::MapRef, child_ids: &[&str]) {
  let page = blocks.insert(txn, "page1", yrs::MapPrelim::default());
  page.insert(txn, "sys:flavour", "myoxus:page");
  let page_children = page.insert(txn, "sys:children", yrs::ArrayPrelim::default());
  page_children.push_back(txn, "note1");

  let note = blocks.insert(txn, "note1", yrs::MapPrelim::default());
  note.insert(txn, "sys:flavour", "myoxus:note");
  let note_children = note.insert(txn, "sys:children", yrs::ArrayPrelim::default());
  for child_id in child_ids {
    note_children.push_back(txn, *child_id);
  }
}

fn reference_slot_fixture() -> Vec<u8> {
  document_graph_test_update(|txn, blocks| {
    insert_page_with_note(txn, blocks, &["container", "task", "paragraph"]);
    for id in ["page1", "note1"] {
      let Some(yrs::Out::YMap(block)) = blocks.get(txn, id) else {
        panic!("reference fixture root")
      };
      block.insert(txn, "sys:id", id);
    }
    for (id, key, kind) in [
      ("container", "context.container", "database"),
      ("task", "context.task", "task"),
    ] {
      let block = blocks.insert(txn, id, yrs::MapPrelim::default());
      block.insert(txn, "sys:id", id);
      block.insert(txn, "sys:flavour", "myoxus:database");
      block.insert(txn, "sys:children", yrs::ArrayPrelim::default());
      block.insert(txn, "prop:serverReferencePresentation", "compact");
      block.insert(
        txn,
        "prop:templateReference",
        json_to_yjs_any(&serde_json::json!({"key":key,"kind":kind,"optional":true})).unwrap(),
      );
    }
    let paragraph = blocks.insert(txn, "paragraph", yrs::MapPrelim::default());
    paragraph.insert(txn, "sys:id", "paragraph");
    paragraph.insert(txn, "sys:flavour", "myoxus:paragraph");
    paragraph.insert(txn, "sys:children", yrs::ArrayPrelim::default());
    paragraph.insert(txn, "prop:text", yrs::TextPrelim::new("Topic {{preparation.title}}"));
  })
}

#[test]
fn native_reference_slots_survive_inspection_then_bind_once_or_disappear_in_library() {
  let source = reference_slot_fixture();
  let captured = document_to_snapshot(&source, "reference-source", "Reference source").unwrap();
  let blocks: Vec<PortableSnapshotBlock> = serde_json::from_value(captured["blocks"].clone()).unwrap();
  let source = snapshot_blocks_to_yjs(&blocks).unwrap();
  assert_eq!(inspect_native_template_references(&source).unwrap().len(), 2);
  let rendered = instantiate_native_template(
    &source,
    &HashMap::from([(
      "preparation.title".into(),
      NativeTemplateVariable::String("{{workspace.name}}".into()),
    )]),
  )
  .unwrap();
  assert_eq!(inspect_native_template_references(&rendered.snapshot).unwrap().len(), 2);
  let targets = NativeTemplateReferenceTargets {
    workspace_id: Uuid::new_v4(),
    database_id: Uuid::new_v4(),
    task_id: Some(Uuid::new_v4()),
  };
  let bound = bind_native_template_references(&rendered.snapshot, Some(&targets)).unwrap();
  assert!(inspect_native_template_references(&bound).unwrap().is_empty());
  let doc = Doc::new();
  doc
    .transact_mut()
    .apply_update(Update::decode_v1(&bound).unwrap())
    .unwrap();
  let blocks = doc.get_or_insert_map("blocks");
  let txn = doc.transact();
  for id in ["container", "task"] {
    let Some(yrs::Out::YMap(block)) = blocks.get(&txn, id) else {
      panic!("bound reference absent")
    };
    assert_eq!(
      block.get(&txn, "prop:serverWorkspaceId").unwrap().to_string(&txn),
      targets.workspace_id.to_string()
    );
    assert_eq!(
      block.get(&txn, "prop:serverDatabaseId").unwrap().to_string(&txn),
      targets.database_id.to_string()
    );
    assert_eq!(
      block.get(&txn, "prop:serverRowId").map(|v| v.to_string(&txn)),
      if id == "task" {
        targets.task_id.map(|id| id.to_string())
      } else {
        None
      }
    );
  }
  assert!(
    extract_text_from_yjs(&bound)
      .unwrap()
      .markdown
      .contains("Topic {{workspace.name}}")
  );
  let library = bind_native_template_references(&rendered.snapshot, None).unwrap();
  let library_doc = Doc::new();
  library_doc
    .transact_mut()
    .apply_update(Update::decode_v1(&library).unwrap())
    .unwrap();
  let library_blocks = library_doc.get_or_insert_map("blocks");
  let library_txn = library_doc.transact();
  assert!(library_blocks.get(&library_txn, "container").is_none());
  assert!(library_blocks.get(&library_txn, "task").is_none());
  assert!(library_blocks.get(&library_txn, "paragraph").is_some());
  assert!(
    extract_text_from_yjs(&library)
      .unwrap()
      .markdown
      .contains("Topic {{workspace.name}}")
  );
  let container_only = bind_native_template_references(
    &rendered.snapshot,
    Some(&NativeTemplateReferenceTargets {
      task_id: None,
      ..targets
    }),
  )
  .unwrap();
  let partial = Doc::new();
  partial
    .transact_mut()
    .apply_update(Update::decode_v1(&container_only).unwrap())
    .unwrap();
  let partial_blocks = partial.get_or_insert_map("blocks");
  assert!(partial_blocks.get(&partial.transact(), "container").is_some());
  assert!(partial_blocks.get(&partial.transact(), "task").is_none());
}

#[test]
fn undefined_optional_defaults_preserve_native_table_and_marked_database_descendants_are_opaque() {
  let source = markdown_to_yjs("Table", "| Name |\n| --- |\n| Visible ordinary cell |").unwrap();
  let doc = Doc::new();
  doc
    .transact_mut()
    .apply_update(Update::decode_v1(&source).unwrap())
    .unwrap();
  let blocks = doc.get_or_insert_map("blocks");
  let table = {
    let txn = doc.transact();

    blocks
      .iter(&txn)
      .find_map(|(_, value)| match value {
        yrs::Out::YMap(block)
          if block
            .get(&txn, "sys:flavour")
            .is_some_and(|value| value.to_string(&txn) == "myoxus:table") =>
        {
          Some(block)
        }
        _ => None,
      })
      .expect("actual imported native table")
  };
  let snapshot = || doc.transact().encode_state_as_update_v1(&StateVector::default());
  let ordinary = extract_text_from_yjs(&snapshot()).unwrap().markdown;
  assert!(ordinary.contains("Visible ordinary cell"));
  {
    let mut txn = doc.transact_mut();
    for key in ["serverRowId", "serverReferencePresentation", "templateReference"] {
      for property in [key.to_string(), format!("{key}.key")] {
        table.insert(&mut txn, format!("prop:{property}"), Any::Undefined);
        table.insert(&mut txn, property, Any::Undefined);
      }
    }
    let props = table.insert(&mut txn, "props", yrs::MapPrelim::default());
    for key in ["serverRowId", "serverReferencePresentation", "templateReference"] {
      props.insert(&mut txn, key, Any::Undefined);
      props.insert(&mut txn, format!("{key}.key"), Any::Undefined);
    }
    assert!(!has_opaque_database_reference(&table, &txn));
  }
  assert_eq!(extract_text_from_yjs(&snapshot()).unwrap().markdown, ordinary);
  {
    let mut txn = doc.transact_mut();
    table.insert(
      &mut txn,
      "props",
      Any::Map(Arc::new(HashMap::from([
        ("templateReference.key".into(), Any::Undefined),
        ("serverReferencePresentation.key".into(), Any::Undefined),
        ("serverRowId.key".into(), Any::Undefined),
      ]))),
    );
    assert!(!has_opaque_database_reference(&table, &txn));
  }
  assert_eq!(extract_text_from_yjs(&snapshot()).unwrap().markdown, ordinary);
  {
    let mut txn = doc.transact_mut();
    // Database references use a different native model than flat tables.
    // Give its cached subtree actual visible content before testing opacity.
    table.insert(&mut txn, "sys:flavour", "myoxus:database");
    table.insert(&mut txn, "prop:title", "PRIVATE cached Database title");
    let children = table.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    children.push_back(&mut txn, "private-reference-child");
    let child = blocks.insert(&mut txn, "private-reference-child", yrs::MapPrelim::default());
    child.insert(&mut txn, "sys:id", "private-reference-child");
    child.insert(&mut txn, "sys:flavour", "myoxus:paragraph");
    child.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    child.insert(
      &mut txn,
      "prop:text",
      yrs::TextPrelim::new("PRIVATE native paragraph descendant"),
    );
    assert!(!has_opaque_database_reference(&table, &txn));
  }
  assert!(
    extract_text_from_yjs(&snapshot())
      .unwrap()
      .markdown
      .contains("PRIVATE native paragraph descendant")
  );
  for (location, key, value) in [
    ("flat", "serverReferencePresentation", Any::String("compact".into())),
    ("flat", "serverReferencePresentation", Any::Null),
    ("flat", "serverReferencePresentation", Any::Bool(false)),
    ("scoped", "serverReferencePresentation", Any::Null),
    ("nested-map", "templateReference", Any::Null),
    ("nested-any", "templateReference", Any::Null),
    ("flat", "templateReference.key", Any::String("context.task".into())),
    ("scoped", "templateReference.key", Any::String("context.task".into())),
    ("nested-map", "templateReference.key", Any::Null),
    ("nested-any", "templateReference.key", Any::Null),
    ("flat", "serverReferencePresentation.kind", Any::Bool(false)),
    ("scoped", "serverReferencePresentation.kind", Any::Null),
    ("nested-map", "serverRowId.key", Any::Null),
    ("nested-any", "serverRowId.key", Any::Bool(false)),
  ] {
    {
      let mut txn = doc.transact_mut();
      for key in ["serverRowId", "serverReferencePresentation", "templateReference"] {
        for property in [key.to_string(), format!("{key}.key"), format!("{key}.kind")] {
          table.insert(&mut txn, format!("prop:{property}"), Any::Undefined);
          table.insert(&mut txn, property, Any::Undefined);
        }
      }
      let props = table.insert(&mut txn, "props", yrs::MapPrelim::default());
      match location {
        "flat" => {
          table.insert(&mut txn, key, value);
        }
        "scoped" => {
          table.insert(&mut txn, format!("prop:{key}"), value);
        }
        "nested-map" => {
          props.insert(&mut txn, key, value);
        }
        "nested-any" => {
          table.insert(
            &mut txn,
            "props",
            Any::Map(Arc::new(HashMap::from([(key.to_string(), value)]))),
          );
        }
        _ => unreachable!(),
      }
      assert!(has_opaque_database_reference(&table, &txn), "{location}");
    }
    let markdown = extract_text_from_yjs(&snapshot()).unwrap().markdown;
    assert!(
      !markdown.contains("PRIVATE"),
      "{location} must hide cached and descendant text: {markdown}"
    );
    assert!(!markdown.contains("Visible ordinary cell"));
  }
}

#[test]
fn malformed_compact_reference_is_rejected_as_source_and_opaque_in_markdown() {
  for property in ["prop:serverReferencePresentation", "prop:templateReference"] {
    let doc = Doc::new();
    doc
      .transact_mut()
      .apply_update(Update::decode_v1(&reference_slot_fixture()).unwrap())
      .unwrap();
    let blocks = doc.get_or_insert_map("blocks");
    {
      let mut txn = doc.transact_mut();
      let Some(yrs::Out::YMap(block)) = blocks.get(&txn, "container") else {
        panic!("slot absent")
      };
      block.remove(&mut txn, "prop:templateReference");
      block.remove(&mut txn, "prop:serverReferencePresentation");
      block.insert(&mut txn, property, Any::Bool(false));
      block.insert(&mut txn, "prop:title", "PRIVATE cached title");
      let Some(yrs::Out::YArray(children)) = block.get(&txn, "sys:children") else {
        panic!("children absent")
      };
      children.push_back(&mut txn, "private");
      let child = blocks.insert(&mut txn, "private", yrs::MapPrelim::default());
      child.insert(&mut txn, "sys:flavour", "myoxus:paragraph");
      child.insert(&mut txn, "prop:text", yrs::TextPrelim::new("PRIVATE cached body"));
      assert!(has_opaque_database_reference(&block, &txn));
    }
    let snapshot = doc.transact().encode_state_as_update_v1(&yrs::StateVector::default());
    if property == "prop:templateReference" {
      assert!(inspect_native_template_references(&snapshot).is_err());
      assert!(instantiate_native_template(&snapshot, &HashMap::new()).is_err());
    }
    let markdown = extract_text_from_yjs(&snapshot).unwrap().markdown;
    assert!(
      !markdown.contains("PRIVATE"),
      "opaque marker must hide cached data: {markdown}"
    );
  }
  let mut blocks: Vec<PortableSnapshotBlock> = serde_json::from_value(serde_json::json!([
    {"id":"page","flavour":"myoxus:page","props":{},"children":["note"]},
    {"id":"note","flavour":"myoxus:note","props":{},"children":["database"]},
    {"id":"database","flavour":"myoxus:database","props":{"title":"PRIVATE cached title"},"children":["child"]},
    {"id":"child","flavour":"myoxus:paragraph","props":{"text":"PRIVATE descendant"},"children":[]}
  ]))
  .unwrap();
  let ordinary = snapshot_blocks_to_yjs(&blocks).unwrap();
  assert!(
    extract_text_from_yjs(&ordinary)
      .unwrap()
      .markdown
      .contains("PRIVATE descendant")
  );
  for property in ["templateReference", "serverRowId", "serverReferencePresentation"] {
    blocks[2].props.insert(property.into(), serde_json::json!({}));
    let snapshot = snapshot_blocks_to_yjs(&blocks).unwrap();
    let doc = Doc::new();
    doc
      .transact_mut()
      .apply_update(Update::decode_v1(&snapshot).unwrap())
      .unwrap();
    let native_blocks = doc.get_or_insert_map("blocks");
    let txn = doc.transact();
    let Some(yrs::Out::YMap(block)) = native_blocks.get(&txn, "database") else {
      panic!("portable Database absent")
    };
    assert!(
      matches!(block.get(&txn, &format!("prop:{property}")), Some(yrs::Out::Any(Any::Map(value))) if value.is_empty())
    );
    assert!(has_opaque_database_reference(&block, &txn));
    if property == "templateReference" {
      assert!(inspect_native_template_references(&snapshot).is_err());
    }
    let markdown = extract_text_from_yjs(&snapshot).unwrap().markdown;
    assert!(!markdown.contains("PRIVATE"), "{property}: {markdown}");
    blocks[2].props.remove(property);
  }
}

#[test]
fn typed_native_rewrite_separates_equal_document_and_asset_keys_and_preserves_literals() {
  let mut options = yrs::Options::with_client_id(yrs::ClientID::new(17));
  options.offset_kind = yrs::OffsetKind::Utf16;
  let doc = Doc::with_options(options);
  let blocks = doc.get_or_insert_map("blocks");
  let update = {
    let mut txn = doc.transact_mut();
    insert_page_with_note(&mut txn, &blocks, &["paragraph", "image", "surface"]);
    let paragraph = blocks.insert(&mut txn, "paragraph", yrs::MapPrelim::default());
    paragraph.insert(&mut txn, "sys:flavour", "myoxus:paragraph");
    paragraph.insert(&mut txn, "prop:caption", "same-key");
    let text = paragraph.insert(
      &mut txn,
      "prop:text",
      yrs::TextPrelim::new("😀 same-key literal same-key"),
    );
    let mut reference = serde_json::json!({"type":"LinkedPage","pageId":"same-key","workspaceId":"source","title":"Alias","params":{"blockIds":["same-key"]}});
    text.format(
      &mut txn,
      3,
      8,
      Attrs::from([(Arc::from("reference"), json_to_yjs_any(&reference).unwrap())]),
    );
    reference = serde_json::json!({"type":"doc","docId":"same-key","workspaceId":"source"});
    let footnote = serde_json::json!({"type":"citation","id":"same-key","reference":reference});
    text.format(
      &mut txn,
      12,
      7,
      Attrs::from([(Arc::from("footnote"), json_to_yjs_any(&footnote).unwrap())]),
    );
    let image = blocks.insert(&mut txn, "image", yrs::MapPrelim::default());
    image.insert(&mut txn, "sys:flavour", "myoxus:image");
    image.insert(&mut txn, "prop:sourceId", "same-key");
    let surface = blocks.insert(&mut txn, "surface", yrs::MapPrelim::default());
    surface.insert(&mut txn, "sys:flavour", "myoxus:surface-ref");
    surface.insert(&mut txn, "prop:reference", "same-key");
    txn.encode_state_as_update_v1(&StateVector::default())
  };
  let documents = extract_document_references_from_yjs(&update).unwrap();
  assert_eq!(documents.occurrences.len(), 2, "element IDs are not document edges");
  let assets = extract_portable_asset_references(&update).unwrap();
  assert_eq!(assets.len(), 1);
  let mut rewrites = documents
    .occurrences
    .iter()
    .map(|occurrence| NativeReferenceRewrite {
      position: occurrence.position.clone(),
      expected_id: occurrence.raw_target_doc_id.clone(),
      expected_workspace_id: occurrence.target_workspace_id.clone(),
      replacement: Some(NativeReferenceReplacement {
        id: "cloned-document".into(),
        workspace_id: Some("target".into()),
      }),
    })
    .collect::<Vec<_>>();
  rewrites.push(NativeReferenceRewrite {
    position: assets[0].position.clone(),
    expected_id: assets[0].raw_source_key.clone(),
    expected_workspace_id: assets[0].workspace_id.clone(),
    replacement: Some(NativeReferenceReplacement {
      id: "private-asset".into(),
      workspace_id: Some("target".into()),
    }),
  });
  let result = rewrite_native_references(&update, &rewrites, 19).unwrap();
  let projected = extract_document_references_from_yjs(&result.full_state).unwrap();
  assert_eq!(projected.occurrences.len(), 2);
  assert!(
    projected
      .occurrences
      .iter()
      .all(|item| item.raw_target_doc_id == "cloned-document" && item.target_workspace_id.as_deref() == Some("target"))
  );
  assert_eq!(
    extract_portable_asset_references(&result.full_state).unwrap()[0].source_key,
    "private-asset"
  );
  let mut txn = doc.transact_mut();
  txn
    .apply_update(Update::decode_v1(&result.incremental_update).unwrap())
    .unwrap();
  let yrs::Out::YMap(paragraph) = blocks.get(&txn, "paragraph").unwrap() else {
    panic!("paragraph retained")
  };
  let yrs::Out::YText(text) = paragraph.get(&txn, "prop:text").unwrap() else {
    panic!("text retained")
  };
  assert_eq!(text.get_string(&txn), "😀 same-key literal same-key");
  assert_eq!(
    block_prop_string(&paragraph, &txn, "caption").as_deref(),
    Some("same-key")
  );
  let yrs::Out::YMap(surface) = blocks.get(&txn, "surface").unwrap() else {
    panic!("surface retained")
  };
  assert_eq!(
    block_prop_string(&surface, &txn, "reference").as_deref(),
    Some("same-key")
  );
  let attributes = text.diff(&txn, YChange::identity);
  assert!(
    attributes
      .iter()
      .any(|chunk| chunk.attributes.as_ref().is_some_and(|attrs| attrs
        .get("footnote")
        .is_some_and(|value| yjs_any_to_json(value)["id"] == "same-key")))
  );
}

#[test]
fn typed_native_omission_preserves_text_and_promotes_embed_children() {
  for legacy_children in [false, true] {
    let update = document_graph_test_update(|txn, blocks| {
      insert_page_with_note(txn, blocks, &["embed", "paragraph", "malformed"]);
      let note = match blocks.get(txn, "note1").unwrap() {
        yrs::Out::YMap(value) => value,
        _ => unreachable!(),
      };
      if legacy_children {
        note.insert(
          txn,
          "sys:children",
          Any::Array(
            vec![
              Any::String("embed".into()),
              Any::String("paragraph".into()),
              Any::String("malformed".into()),
            ]
            .into(),
          ),
        );
      }
      let embed = blocks.insert(txn, "embed", yrs::MapPrelim::default());
      embed.insert(txn, "sys:flavour", "myoxus:embed-linked-doc");
      embed.insert(txn, "prop:pageId", "missing");
      let children = embed.insert(txn, "sys:children", yrs::ArrayPrelim::default());
      children.push_back(txn, "child");
      let child = blocks.insert(txn, "child", yrs::MapPrelim::default());
      child.insert(txn, "sys:flavour", "myoxus:paragraph");
      child.insert(txn, "prop:text", yrs::TextPrelim::new("Retained child"));
      let paragraph = blocks.insert(txn, "paragraph", yrs::MapPrelim::default());
      paragraph.insert(txn, "sys:flavour", "myoxus:paragraph");
      let text = paragraph.insert(
        txn,
        "prop:text",
        yrs::TextPrelim::new("Readable text |   |   literal missing"),
      );
      text.format(txn, 0, 8, linked_page_attrs("missing"));
      text.format(txn, 16, 1, linked_page_attrs("missing"));
      text.format(txn, 20, 1, linked_page_attrs("valid"));
      paragraph.insert(txn, "prop:caption", "missing");
      let malformed = blocks.insert(txn, "malformed", yrs::MapPrelim::default());
      malformed.insert(txn, "sys:flavour", "myoxus:embed-synced-doc");
      malformed.insert(txn, "prop:pageId", 42);
    });
    let legacy = NativeReferenceRewrite {
      position: NativeReferencePosition::BlockProperty {
        block_id: "malformed".into(),
        property: "prop:pageId".into(),
      },
      expected_id: "42".into(),
      expected_workspace_id: None,
      replacement: Some(NativeReferenceReplacement {
        id: "historical-target".into(),
        workspace_id: Some("source-workspace".into()),
      }),
    };
    let historical = rewrite_native_references(&update, std::slice::from_ref(&legacy), 113).unwrap();
    let occurrence = extract_document_references_from_yjs(&historical.full_state)
      .unwrap()
      .occurrences
      .into_iter()
      .find(|occurrence| occurrence.source_block_id == "malformed")
      .unwrap();
    assert_eq!(occurrence.raw_target_doc_id, "historical-target");
    assert_eq!(occurrence.target_workspace_id.as_deref(), Some("source-workspace"));
    assert!(
      rewrite_native_references(
        &update,
        &[NativeReferenceRewrite {
          expected_id: "43".into(),
          ..legacy
        }],
        113
      )
      .is_err()
    );
    let rewrites = extract_document_references_from_yjs(&update)
      .unwrap()
      .occurrences
      .into_iter()
      .map(|occurrence| NativeReferenceRewrite {
        position: occurrence.position,
        expected_id: occurrence.raw_target_doc_id.clone(),
        expected_workspace_id: occurrence.target_workspace_id,
        replacement: (occurrence.raw_target_doc_id == "valid").then(|| NativeReferenceReplacement {
          id: "valid".into(),
          workspace_id: Some("source-workspace".into()),
        }),
      })
      .collect::<Vec<_>>();
    let result = rewrite_native_references(&update, &rewrites, 112).unwrap();
    let retained = extract_document_references_from_yjs(&result.full_state)
      .unwrap()
      .occurrences;
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].raw_target_doc_id, "valid");
    assert_eq!(retained[0].target_workspace_id.as_deref(), Some("source-workspace"));
    let doc = Doc::new();
    let blocks = doc.get_or_insert_map("blocks");
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(&result.full_state).unwrap())
      .unwrap();
    assert!(blocks.get(&txn, "embed").is_none());
    assert!(blocks.get(&txn, "malformed").is_none());
    let yrs::Out::YMap(note) = blocks.get(&txn, "note1").unwrap() else {
      unreachable!()
    };
    assert_eq!(block_children(&note, &txn), vec!["child", "paragraph"]);
    let yrs::Out::YMap(paragraph) = blocks.get(&txn, "paragraph").unwrap() else {
      unreachable!()
    };
    let yrs::Out::YText(text) = paragraph.get(&txn, "prop:text").unwrap() else {
      unreachable!()
    };
    assert_eq!(text.get_string(&txn), "Readable text |  |   literal missing");
    assert_eq!(
      block_prop_string(&paragraph, &txn, "caption").as_deref(),
      Some("missing")
    );
  }
}

#[test]
fn snapshot_resource_rewrite_updates_block_properties_and_text_attributes() {
  let update = document_graph_test_update(|txn, blocks| {
    let image = blocks.insert(txn, "image", yrs::MapPrelim::default());
    image.insert(txn, "sys:flavour", "myoxus:image");
    image.insert(txn, "prop:sourceId", "myoxus-snapshot-asset:image-0");
    let paragraph = blocks.insert(txn, "paragraph", yrs::MapPrelim::default());
    paragraph.insert(txn, "sys:flavour", "myoxus:paragraph");
    let text = paragraph.insert(txn, "prop:text", yrs::TextPrelim::new("Tärget"));
    text.format(txn, 0, 7, linked_page_attrs("myoxus-snapshot-document:row-content-1"));
  });
  let replacements = HashMap::from([
    (
      "myoxus-snapshot-asset:image-0".to_string(),
      "workspace/image.png".to_string(),
    ),
    (
      "myoxus-snapshot-document:row-content-1".to_string(),
      "11111111-1111-4111-8111-111111111111".to_string(),
    ),
  ]);

  let resources = collect_yjs_resource_values(&update).expect("resource inventory succeeds");
  assert!(resources.contains("myoxus-snapshot-asset:image-0"));
  assert!(resources.contains("myoxus-snapshot-document:row-content-1"));

  let rewritten = rewrite_snapshot_resource_uris(&update, &replacements).expect("rewrite succeeds");
  let references = extract_document_references_from_yjs(&rewritten).expect("references decode");
  assert_eq!(references.occurrences.len(), 1);
  assert_eq!(
    references.occurrences[0].raw_target_doc_id,
    "11111111-1111-4111-8111-111111111111"
  );
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  let mut txn = doc.transact_mut();
  txn
    .apply_update(Update::decode_v1(&rewritten).expect("rewritten update decodes"))
    .expect("rewritten update applies");
  let image = match blocks.get(&txn, "image") {
    Some(yrs::Out::YMap(image)) => image,
    _ => panic!("image block missing"),
  };
  assert_eq!(
    block_prop_string(&image, &txn, "sourceId").as_deref(),
    Some("workspace/image.png")
  );
}

#[test]
fn snapshot_resource_rewrite_rejects_unresolved_reserved_uri() {
  let update = document_graph_test_update(|txn, blocks| {
    let image = blocks.insert(txn, "image", yrs::MapPrelim::default());
    image.insert(txn, "prop:sourceId", "myoxus-snapshot-asset:missing");
  });

  let error = rewrite_snapshot_resource_uris(&update, &HashMap::new()).expect_err("URI must resolve");
  assert!(error.contains("unresolved reserved snapshot URI"));
}

#[test]
fn document_reference_extractor_reads_inline_linked_page_attrs() {
  let update = document_graph_test_update(|txn, blocks| {
    insert_page_with_note(txn, blocks, &["para1"]);
    let para = blocks.insert(txn, "para1", yrs::MapPrelim::default());
    para.insert(txn, "sys:flavour", "myoxus:paragraph");
    para.insert(txn, "sys:children", yrs::ArrayPrelim::default());
    let text = para.insert(txn, "prop:text", yrs::TextPrelim::new("See target document"));
    text.format(txn, 4, 6, linked_page_attrs("target-doc-raw"));
  });

  let result = extract_document_references_from_yjs(&update).expect("extract document references");
  assert_eq!(result.occurrences.len(), 1);
  let occurrence = &result.occurrences[0];
  assert_eq!(occurrence.source_block_id, "para1");
  assert_eq!(occurrence.source_parent_block_id.as_deref(), Some("note1"));
  assert_eq!(occurrence.source_parent_flavour.as_deref(), Some("myoxus:note"));
  assert_eq!(occurrence.raw_target_doc_id, "target-doc-raw");
  assert_eq!(occurrence.link_kind, DocumentReferenceLinkKind::InlineReference);
  assert_eq!(occurrence.markdown_preview, "target");
  assert_eq!(occurrence.params_json["mode"], "page");
  assert_eq!(occurrence.params_json["blockIds"][0], "block-a");
  assert!(
    occurrence.params_json.get("pageId").is_none(),
    "raw target id must not be duplicated into params_json"
  );
}

#[test]
fn native_template_instantiation_preserves_references_and_expands_list_blocks() {
  let update = document_graph_test_update(|txn, blocks| {
    insert_page_with_note(txn, blocks, &["para1", "list1"]);
    let page = match blocks.get(txn, "page1") {
      Some(yrs::Out::YMap(page)) => page,
      _ => panic!("page block missing"),
    };
    page.insert(txn, "prop:title", yrs::TextPrelim::new("Plan {{name}}"));
    let para = blocks.insert(txn, "para1", yrs::MapPrelim::default());
    para.insert(txn, "sys:id", "para1");
    para.insert(txn, "sys:flavour", "myoxus:paragraph");
    para.insert(txn, "sys:children", yrs::ArrayPrelim::default());
    let text = para.insert(txn, "prop:text", yrs::TextPrelim::new("See target for {{name}}"));
    text.format(txn, 4, 6, linked_page_attrs("target-doc-raw"));
    let list = blocks.insert(txn, "list1", yrs::MapPrelim::default());
    list.insert(txn, "sys:id", "list1");
    list.insert(txn, "sys:flavour", "myoxus:list");
    list.insert(txn, "sys:children", yrs::ArrayPrelim::default());
    list.insert(txn, "prop:type", "bulleted");
    list.insert(txn, "prop:text", yrs::TextPrelim::new("{{items}}"));
  });
  let result = instantiate_native_template(
    &update,
    &HashMap::from([
      ("name".to_string(), NativeTemplateVariable::String("Atlas".to_string())),
      (
        "items".to_string(),
        NativeTemplateVariable::StringList(vec!["First".to_string(), "Second".to_string()]),
      ),
    ]),
  )
  .expect("instantiate native template");
  assert!(result.unresolved_variables.is_empty());
  let extracted = extract_text_from_yjs(&result.snapshot).expect("extract instantiated content");
  assert_eq!(extracted.title.as_deref(), Some("Plan Atlas"));
  assert!(extracted.markdown.contains("See target for Atlas"));
  assert!(extracted.markdown.contains("First"));
  assert!(extracted.markdown.contains("Second"));
  let references = extract_document_references_from_yjs(&result.snapshot).expect("extract preserved reference");
  assert_eq!(references.occurrences.len(), 1);
  assert_eq!(references.occurrences[0].raw_target_doc_id, "target-doc-raw");

  let unresolved = instantiate_native_template(&update, &HashMap::new()).expect("scan unresolved variables");
  assert_eq!(unresolved.unresolved_variables, vec!["items", "name"]);
}

#[test]
fn native_template_cells_preserve_marks_and_geometry_without_changing_source() {
  let update = document_graph_test_update(|txn, blocks| {
    insert_page_with_note(txn, blocks, &["table"]);
    let table = blocks.insert(txn, "table", yrs::MapPrelim::default());
    table.insert(txn, "sys:id", "table");
    table.insert(txn, "sys:flavour", "myoxus:table");
    table.insert(txn, "sys:children", yrs::ArrayPrelim::default());
    table.insert(txn, "prop:rows.r.rowId", "r");
    table.insert(txn, "prop:columns.c.width", 240);
    let text = table.insert(
      txn,
      "prop:cells.r:c.text",
      yrs::TextPrelim::new("{{organization_name}}"),
    );
    text.format(txn, 0, 21, yrs::types::Attrs::from([("bold".into(), Any::Bool(true))]));
  });
  let source = update.clone();
  let result = instantiate_native_template(
    &update,
    &HashMap::from([(
      "organization_name".into(),
      NativeTemplateVariable::String("My organization".into()),
    )]),
  )
  .expect("instantiate native cell");
  assert!(result.unresolved_variables.is_empty());
  let doc = Doc::new();
  doc
    .transact_mut()
    .apply_update(Update::decode_v1(&result.snapshot).expect("decode result"))
    .expect("apply result");
  let blocks = doc.get_or_insert_map("blocks");
  let txn = doc.transact();
  let Some(yrs::Out::YMap(table)) = blocks.get(&txn, "table") else {
    panic!("same table missing")
  };
  assert_eq!(table.get(&txn, "prop:rows.r.rowId").unwrap().to_string(&txn), "r");
  assert_eq!(table.get(&txn, "prop:columns.c.width").unwrap().to_string(&txn), "240");
  let Some(yrs::Out::YText(text)) = table.get(&txn, "prop:cells.r:c.text") else {
    panic!("native cell missing")
  };
  assert_eq!(text.get_string(&txn), "My organization");
  let segments = text.diff(&txn, yrs::types::text::YChange::identity);
  assert_eq!(segments.len(), 1);
  assert_eq!(
    segments[0].attributes.as_ref().unwrap().get("bold"),
    Some(&Any::Bool(true))
  );
  assert_eq!(update, source);
  assert_eq!(
    instantiate_native_template(&update, &HashMap::new())
      .unwrap()
      .unresolved_variables,
    vec!["organization_name"]
  );
}

#[test]
fn native_template_callout_title_and_body_discover_and_substitute_preserving_attrs() {
  let update = document_graph_test_update(|txn, blocks| {
    insert_page_with_note(txn, blocks, &["callout1", "callout_legacy"]);
    let callout = blocks.insert(txn, "callout1", yrs::MapPrelim::default());
    callout.insert(txn, "sys:id", "callout1");
    callout.insert(txn, "sys:flavour", "myoxus:callout");
    callout.insert(txn, "sys:children", yrs::ArrayPrelim::default());
    callout.insert(txn, "prop:type", "info");
    let title = callout.insert(
      txn,
      "prop:title",
      yrs::TextPrelim::new("Summary · {{date}} · {{input.topic}}"),
    );
    title.format(txn, 0, 7, yrs::types::Attrs::from([("bold".into(), Any::Bool(true))]));
    let body = callout.insert(
      txn,
      "prop:text",
      yrs::TextPrelim::new("See ref for {{input.owner}} on {{date}}"),
    );
    body.format(txn, 4, 3, linked_page_attrs("callout-target-doc"));

    // Legacy `affine:callout` flavour alias with unprefixed `title`/`text` keys.
    let legacy = blocks.insert(txn, "callout_legacy", yrs::MapPrelim::default());
    legacy.insert(txn, "sys:id", "callout_legacy");
    legacy.insert(txn, "sys:flavour", "affine:callout");
    legacy.insert(txn, "sys:children", yrs::ArrayPrelim::default());
    legacy.insert(txn, "title", yrs::TextPrelim::new("Legacy {{date}}"));
    legacy.insert(txn, "text", yrs::TextPrelim::new("Body {{input.topic}}"));
  });

  let inspection = inspect_native_template(&update).expect("inspect callout template");
  assert_eq!(
    inspection.required_variables,
    vec!["date", "input.owner", "input.topic"]
  );
  assert!(
    inspection
      .diagnostics
      .iter()
      .any(|d| d.block_id == "callout1" && d.kind == "title" && d.name.as_deref() == Some("input.topic"))
  );
  assert!(
    inspection
      .diagnostics
      .iter()
      .any(|d| d.block_id == "callout1" && d.kind == "text" && d.name.as_deref() == Some("input.owner"))
  );

  let result = instantiate_native_template(
    &update,
    &HashMap::from([
      ("date".into(), NativeTemplateVariable::String("2026-12-27".into())),
      ("input.topic".into(), NativeTemplateVariable::String("Release".into())),
      ("input.owner".into(), NativeTemplateVariable::String("Alice".into())),
    ]),
  )
  .expect("instantiate callout template");
  assert!(result.unresolved_variables.is_empty());

  let doc = Doc::new();
  doc
    .transact_mut()
    .apply_update(Update::decode_v1(&result.snapshot).expect("decode snapshot"))
    .expect("apply snapshot");
  let blocks = doc.get_or_insert_map("blocks");
  let txn = doc.transact();
  let Some(yrs::Out::YMap(callout)) = blocks.get(&txn, "callout1") else {
    panic!("callout1 missing");
  };
  let Some(yrs::Out::YText(title)) = callout.get(&txn, "prop:title") else {
    panic!("callout1 prop:title missing");
  };
  assert_eq!(title.get_string(&txn), "Summary · 2026-12-27 · Release");
  let title_chunks = title.diff(&txn, yrs::types::text::YChange::identity);
  assert_eq!(
    title_chunks[0].attributes.as_ref().and_then(|a| a.get("bold")),
    Some(&Any::Bool(true))
  );
  let Some(yrs::Out::YText(body)) = callout.get(&txn, "prop:text") else {
    panic!("callout1 prop:text missing");
  };
  assert_eq!(body.get_string(&txn), "See ref for Alice on 2026-12-27");
  let refs = extract_document_references_from_yjs(&result.snapshot).expect("extract preserved callout ref");
  assert_eq!(refs.occurrences.len(), 1);
  assert_eq!(refs.occurrences[0].raw_target_doc_id, "callout-target-doc");

  let Some(yrs::Out::YMap(legacy)) = blocks.get(&txn, "callout_legacy") else {
    panic!("callout_legacy missing");
  };
  let Some(yrs::Out::YText(legacy_title)) = legacy.get(&txn, "title") else {
    panic!("callout_legacy title missing");
  };
  assert_eq!(legacy_title.get_string(&txn), "Legacy 2026-12-27");
  let Some(yrs::Out::YText(legacy_body)) = legacy.get(&txn, "text") else {
    panic!("callout_legacy text missing");
  };
  assert_eq!(legacy_body.get_string(&txn), "Body Release");

  let unresolved = instantiate_native_template(&update, &HashMap::new()).expect("unresolved callout variables");
  assert_eq!(
    unresolved.unresolved_variables,
    vec!["date", "input.owner", "input.topic"]
  );
}

#[test]
fn document_reference_extractor_reads_embed_and_surface_refs() {
  let update = document_graph_test_update(|txn, blocks| {
    insert_page_with_note(txn, blocks, &["linked1", "synced1", "surface1"]);
    for (id, flavour, page_id) in [
      ("linked1", "myoxus:embed-linked-doc", "linked-doc"),
      ("synced1", "myoxus:embed-synced-doc", "synced-doc"),
      ("surface1", "myoxus:surface-ref", "surface-doc"),
    ] {
      let block = blocks.insert(txn, id, yrs::MapPrelim::default());
      block.insert(txn, "sys:flavour", flavour);
      block.insert(txn, "sys:children", yrs::ArrayPrelim::default());
      block.insert(txn, "prop:pageId", page_id);
    }
  });

  let result = extract_document_references_from_yjs(&update).expect("extract document references");
  let kinds: Vec<_> = result
    .occurrences
    .iter()
    .map(|occurrence| (occurrence.raw_target_doc_id.as_str(), occurrence.link_kind))
    .collect();
  assert_eq!(
    kinds,
    vec![
      ("linked-doc", DocumentReferenceLinkKind::EmbedLinkedDoc),
      ("surface-doc", DocumentReferenceLinkKind::SurfaceRef),
      ("synced-doc", DocumentReferenceLinkKind::EmbedSyncedDoc),
    ],
    "block IDs sort deterministically while preserving link kinds"
  );
}

#[test]
fn document_reference_extractor_marks_database_cell_references() {
  let update = document_graph_test_update(|txn, blocks| {
    insert_page_with_note(txn, blocks, &["db1"]);
    let database = blocks.insert(txn, "db1", yrs::MapPrelim::default());
    database.insert(txn, "sys:flavour", "myoxus:database");
    database.insert(txn, "sys:children", yrs::ArrayPrelim::default());
    let cell = database.insert(
      txn,
      "prop:cells.row-1:field-1.text",
      yrs::TextPrelim::new("Cell target"),
    );
    cell.format(txn, 5, 6, linked_page_attrs("cell-linked-doc"));
  });

  let result = extract_document_references_from_yjs(&update).expect("extract document references");
  assert_eq!(result.occurrences.len(), 1);
  assert_eq!(
    result.occurrences[0].link_kind,
    DocumentReferenceLinkKind::DatabaseCellReference
  );
  assert_eq!(result.occurrences[0].raw_target_doc_id, "cell-linked-doc");
  assert_eq!(result.occurrences[0].markdown_preview, "target");
}

#[test]
fn document_reference_extractor_keeps_invalid_page_id_raw() {
  let update = document_graph_test_update(|txn, blocks| {
    insert_page_with_note(txn, blocks, &["para1"]);
    let para = blocks.insert(txn, "para1", yrs::MapPrelim::default());
    para.insert(txn, "sys:flavour", "myoxus:paragraph");
    para.insert(txn, "sys:children", yrs::ArrayPrelim::default());
    let text = para.insert(txn, "prop:text", yrs::TextPrelim::new("Broken target"));
    text.format(txn, 7, 6, linked_page_attrs("not-a-uuid"));
  });

  let result = extract_document_references_from_yjs(&update).expect("extract document references");
  assert_eq!(result.occurrences.len(), 1);
  assert_eq!(result.occurrences[0].raw_target_doc_id, "not-a-uuid");
}

#[test]
fn document_reference_extractor_ignores_non_document_graph_edges() {
  let update = document_graph_test_update(|txn, blocks| {
    insert_page_with_note(txn, blocks, &["para1", "attachment1"]);
    let para = blocks.insert(txn, "para1", yrs::MapPrelim::default());
    para.insert(txn, "sys:flavour", "myoxus:paragraph");
    para.insert(txn, "sys:children", yrs::ArrayPrelim::default());
    let text = para.insert(txn, "prop:text", yrs::TextPrelim::new("URL footnote"));
    text.format(
      txn,
      0,
      3,
      Attrs::from([(Arc::from("link"), Any::String(Arc::from("https://example.com")))]),
    );
    let mut footnote_payload: HashMap<String, Any> = HashMap::new();
    footnote_payload.insert(
      "label".to_string(),
      Any::String(Arc::from("https://example.com/footnote")),
    );
    text.format(
      txn,
      4,
      8,
      Attrs::from([(Arc::from("footnote"), Any::Map(Arc::new(footnote_payload)))]),
    );

    let attachment = blocks.insert(txn, "attachment1", yrs::MapPrelim::default());
    attachment.insert(txn, "sys:flavour", "myoxus:attachment");
    attachment.insert(txn, "sys:children", yrs::ArrayPrelim::default());
    attachment.insert(txn, "prop:sourceId", "blob-id");
  });

  let result = extract_document_references_from_yjs(&update).expect("extract document references");
  assert!(
    result.occurrences.is_empty(),
    "URL links, footnotes and attachments must not become Document Graph edges"
  );
}

#[test]
fn test_merge_updates() {
  let doc1 = Doc::new();
  let text = doc1.get_or_insert_text("content");
  let update1 = {
    let mut tx = doc1.transact_mut();
    text.insert(&mut tx, 0, "Hello ");
    tx.encode_update_v1()
  };

  let doc2 = Doc::new();
  let text2 = doc2.get_or_insert_text("content");
  let update2 = {
    let mut tx = doc2.transact_mut();
    text2.insert(&mut tx, 0, "World");
    tx.encode_update_v1()
  };

  let merged = merge_updates(vec![update1, update2]).expect("Merge failed");

  let final_doc = Doc::new();
  let final_text = final_doc.get_or_insert_text("content");
  {
    let mut tx = final_doc.transact_mut();
    tx.apply_update(Update::decode_v1(&merged).unwrap())
      .expect("apply yjs update");
  }

  let content = final_text.get_string(&final_doc.transact());
  assert!(content.contains("Hello"));
  assert!(content.contains("World"));
}

#[test]
fn test_remove_pages_from_root_doc_removes_only_target_page() {
  let initial = create_initial_workspace_doc("Workspace");
  let add = add_pages_to_root_doc(
    std::slice::from_ref(&initial),
    &[
      ("page-alpha".to_string(), "Alpha".to_string()),
      ("page-beta".to_string(), "Beta".to_string()),
    ],
  )
  .expect("add pages");
  let full_before = merge_updates(vec![initial, add]).expect("merge before removal");

  let removal =
    remove_pages_from_root_doc(&full_before, &["page-alpha".to_string()]).expect("remove page-alpha from root doc");
  assert_eq!(removal.removed_entries, 1);
  assert!(
    !removal.update.is_empty(),
    "removal must produce an incremental Yjs update"
  );

  let full_after = merge_updates(vec![full_before, removal.update]).expect("merge after removal");
  let page_ids: Vec<String> = extract_page_trash_state(&full_after)
    .expect("extract pages")
    .into_iter()
    .map(|entry| entry.id)
    .collect();
  assert_eq!(page_ids, vec!["page-beta".to_string()]);
}

#[test]
fn test_extract_page_trash_state_from_updates_uses_client_visible_sequence() {
  let initial = create_initial_workspace_doc("Workspace");
  let add = add_pages_to_root_doc(
    std::slice::from_ref(&initial),
    &[("page-alpha".to_string(), "Alpha".to_string())],
  )
  .expect("add page");
  let full_before = merge_updates(vec![initial.clone(), add.clone()]).expect("merge before removal");
  let removal =
    remove_pages_from_root_doc(&full_before, &["page-alpha".to_string()]).expect("remove page-alpha from root doc");

  let entries =
    extract_page_trash_state_from_updates(&[initial, add, removal.update]).expect("extract sequential root updates");

  assert!(
    entries.is_empty(),
    "sequential root extraction must match the client-visible array and ignore removed page structs"
  );
}

#[test]
fn test_add_pages_to_root_doc_repairs_existing_trashed_page_without_duplicate() {
  let initial = create_initial_workspace_doc("Workspace");
  let add = add_pages_to_root_doc(
    std::slice::from_ref(&initial),
    &[("page-alpha".to_string(), "Alpha".to_string())],
  )
  .expect("add page");
  let full = merge_updates(vec![initial.clone(), add.clone()]).expect("merge before trash");
  let trash = set_root_page_trash(&full, "page-alpha", true);

  let repair = add_pages_to_root_doc(
    &[initial, add, trash],
    &[("page-alpha".to_string(), "Alpha restored".to_string())],
  )
  .expect("repair hidden seed page");
  let repaired = merge_updates(vec![full, repair]).expect("merge repaired root doc");
  let entries = extract_page_trash_state(&repaired).expect("extract repaired root state");

  assert_eq!(entries.len(), 1, "repair must not append a duplicate root entry");
  assert_eq!(entries[0].id, "page-alpha");
  assert_eq!(entries[0].title.as_deref(), Some("Alpha restored"));
  assert!(
    !entries[0].is_trashed,
    "repair must clear root meta.pages trash state for a live imported page"
  );
}

#[test]
fn update_root_page_metadata_changes_only_the_requested_page_projection() {
  let initial = create_initial_workspace_doc("Workspace");
  let add = add_pages_to_root_doc(
    std::slice::from_ref(&initial),
    &[
      ("page-alpha".to_string(), "Alpha".to_string()),
      ("page-beta".to_string(), "Beta".to_string()),
    ],
  )
  .expect("add pages");
  let full = merge_updates(vec![initial, add]).expect("merge root state");
  let mutation = update_root_page_metadata(
    &full,
    "page-alpha",
    Some("Alpha renamed"),
    Some(true),
    Some(1_700_000_000_000),
    1_700_000_000_123,
  )
  .expect("update page metadata");
  assert_eq!(mutation.matched_entries, 1);
  assert!(!mutation.update.is_empty());

  let updated = merge_updates(vec![full, mutation.update]).expect("merge metadata delta");
  let entries = extract_page_trash_state(&updated).expect("extract root page projections");
  let alpha = entries.iter().find(|entry| entry.id == "page-alpha").expect("alpha");
  let beta = entries.iter().find(|entry| entry.id == "page-beta").expect("beta");
  assert_eq!(alpha.title.as_deref(), Some("Alpha renamed"));
  assert!(alpha.is_trashed);
  assert_eq!(beta.title.as_deref(), Some("Beta"));
  assert!(!beta.is_trashed);
}

#[test]
fn update_document_title_preserves_existing_body_blocks() {
  let initial = markdown_to_yjs("Old title", "Body marker that must survive").expect("create canonical document");
  let delta = update_document_title(&initial, "New title").expect("update canonical title");
  assert!(!delta.is_empty());
  let updated = merge_updates(vec![initial, delta]).expect("merge title delta");
  let extracted = extract_text_from_yjs(&updated).expect("extract updated document");
  assert_eq!(extracted.title.as_deref(), Some("New title"));
  assert!(extracted.markdown.contains("Body marker that must survive"));
}

#[test]
fn test_workspace_root_metadata_preserves_trashed_pages() {
  let initial = create_initial_workspace_doc("Workspace");
  let add = add_pages_to_root_doc(
    std::slice::from_ref(&initial),
    &[("page-alpha".to_string(), "Alpha".to_string())],
  )
  .expect("add page");
  let full = merge_updates(vec![initial, add]).expect("merge root doc");
  let trash = set_root_page_trash(&full, "page-alpha", true);
  let with_trash = merge_updates(vec![full, trash]).expect("merge trash state");

  let metadata = extract_workspace_root_metadata(&with_trash).expect("extract portable root metadata");
  assert_eq!(metadata.pages.len(), 1, "trash must not drop a portable document");
  assert_eq!(metadata.pages[0].id, "page-alpha");
  assert!(metadata.pages[0].is_trashed);
  let catalog = serde_json::json!([{"id": "archived", "value": "Archived", "color": "tag.blue", "archived": true, "description": "Portable"}]);
  let projected = project_workspace_tags_in_root_doc(
    &with_trash,
    &catalog,
    &HashMap::from([("page-alpha".to_string(), vec!["archived".to_string()])]),
  )
  .unwrap();
  let portable = extract_workspace_root_metadata(&projected).unwrap();
  assert_eq!(portable.workspace_tags, catalog);
  assert_eq!(portable.pages[0].tags, serde_json::json!(["archived"]));
  assert!(portable.pages[0].is_trashed);
  assert_eq!(
    extract_workspace_root_metadata(&with_trash).unwrap(),
    metadata,
    "detached projection must not change its source"
  );
  // Deployed scalar JSON containers require the same selective cleanup as
  // shared Y.Map/Y.Array metadata, without dropping unrelated properties.
  let plain = Doc::new();
  let meta = plain.get_or_insert_map("meta");
  {
    let mut txn = plain.transact_mut();
    meta.insert(
      &mut txn,
      "properties",
      json_to_yjs_any(&serde_json::json!({"other":"retained", "tags":{"options":catalog}})).unwrap(),
    );
    meta.insert(
      &mut txn,
      "pages",
      json_to_yjs_any(&serde_json::json!([
        {"id":"first", "title":"First", "tags":["archived"]},
        {"id":"second", "title":"Second", "trash":true, "tags":[]}
      ]))
      .unwrap(),
    );
  }
  let original = plain.transact().encode_state_as_update_v1(&StateVector::default());
  let partial = reconcile_workspace_labels_in_root_doc(&original, &HashSet::from(["first".to_string()])).unwrap();
  assert!(
    !partial.catalog_removed,
    "unconfirmed empty fields still require a decision"
  );
  let partial_state = merge_updates(vec![original.clone(), partial.update]).unwrap();
  let partial_meta = extract_workspace_root_metadata(&partial_state).unwrap();
  assert!(!partial_meta.pages[0].tags_present);
  assert!(partial_meta.pages[1].tags_present);
  assert_eq!(partial_meta.workspace_tags, catalog);
  let completed =
    reconcile_workspace_labels_in_root_doc(&partial_state, &HashSet::from(["second".to_string()])).unwrap();
  assert!(completed.catalog_removed);
  let completed_state = merge_updates(vec![partial_state, completed.update]).unwrap();
  let final_meta = extract_workspace_root_metadata(&completed_state).unwrap();
  assert_eq!(final_meta.pages[0].title.as_deref(), Some("First"));
  assert!(final_meta.pages[1].is_trashed);
  assert!(final_meta.pages.iter().all(|page| !page.tags_present));
  let restored = Doc::new();
  restored
    .transact_mut()
    .apply_update(Update::decode_v1(&completed_state).unwrap())
    .unwrap();
  let other = workspace_label_child(
    restored
      .get_or_insert_map("meta")
      .get(&restored.transact(), "properties")
      .unwrap(),
    "other",
    &restored.transact(),
  )
  .unwrap();
  assert!(matches!(other, Some(yrs::Out::Any(Any::String(value))) if value.as_ref() == "retained"));
  assert!(
    reconcile_workspace_labels_in_root_doc(
      &completed_state,
      &HashSet::from(["first".to_string(), "second".to_string()])
    )
    .unwrap()
    .update
    .is_empty()
  );
  assert!(
    extract_workspace_root_metadata(&original)
      .unwrap()
      .pages
      .iter()
      .all(|page| page.tags_present)
  );
}

#[test]
fn test_remove_pages_from_root_doc_removes_duplicate_entries_idempotently() {
  let initial = create_initial_workspace_doc("Workspace");
  let add = append_raw_root_pages_update(
    &initial,
    &[
      ("page-dup".to_string(), "Duplicate A".to_string()),
      ("page-keep".to_string(), "Keep".to_string()),
      ("page-dup".to_string(), "Duplicate B".to_string()),
    ],
  )
  .expect("create legacy duplicate pages");
  let full_before = merge_updates(vec![initial, add]).expect("merge before removal");

  let removal =
    remove_pages_from_root_doc(&full_before, &["page-dup".to_string()]).expect("remove duplicate page entries");
  assert_eq!(
    removal.removed_entries, 2,
    "all duplicate root-meta entries must be removed"
  );

  let full_after = merge_updates(vec![full_before.clone(), removal.update]).expect("merge after removal");
  let page_ids: Vec<String> = extract_page_trash_state(&full_after)
    .expect("extract pages")
    .into_iter()
    .map(|entry| entry.id)
    .collect();
  assert_eq!(page_ids, vec!["page-keep".to_string()]);

  let second = remove_pages_from_root_doc(&full_after, &["page-dup".to_string()]).expect("second remove is no-op");
  assert_eq!(second.removed_entries, 0);
  assert!(
    second.update.is_empty(),
    "idempotent no-op must not write a root-doc update"
  );
}

fn append_raw_root_pages_update(root_doc_update: &[u8], pages: &[(String, String)]) -> Result<Vec<u8>, String> {
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  {
    let update = Update::decode_v1(root_doc_update).map_err(|e| e.to_string())?;
    let mut txn = doc.transact_mut();
    txn.apply_update(update).map_err(|e| e.to_string())?;
  }
  let sv_before = doc.transact().state_vector();
  {
    let mut txn = doc.transact_mut();
    let pages_array = match meta.get(&txn, "pages") {
      Some(yrs::Out::YArray(arr)) => arr,
      _ => return Err("append_raw_root_pages_update: root meta.pages missing".to_string()),
    };
    for (page_id, title) in pages {
      // This intentionally bypasses add_pages_to_root_doc's repair logic so
      // the removal test covers stale legacy root metadata with duplicates.
      let entry = yrs::MapPrelim::from([
        ("id".to_string(), yrs::Any::String(page_id.clone().into())),
        ("title".to_string(), yrs::Any::String(title.clone().into())),
      ]);
      pages_array.push_back(&mut txn, entry);
    }
  }
  Ok(doc.transact().encode_diff_v1(&sv_before))
}

fn set_root_page_trash(root_doc_update: &[u8], page_id: &str, is_trashed: bool) -> Vec<u8> {
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  {
    let update = Update::decode_v1(root_doc_update).expect("decode root doc update");
    let mut txn = doc.transact_mut();
    txn.apply_update(update).expect("apply root doc update");
  }

  let sv_before = doc.transact().state_vector();
  {
    let mut txn = doc.transact_mut();
    let Some(yrs::Out::YArray(pages)) = meta.get(&txn, "pages") else {
      panic!("root meta.pages missing");
    };
    let page = pages
      .iter(&txn)
      .find_map(|item| {
        let yrs::Out::YMap(page) = item else {
          return None;
        };
        match page.get(&txn, "id") {
          Some(yrs::Out::Any(yrs::Any::String(id))) if id.as_ref() == page_id => Some(page),
          _ => None,
        }
      })
      .expect("root page entry exists");

    if is_trashed {
      page.insert(&mut txn, "trash", yrs::Any::Bool(true));
    } else {
      page.remove(&mut txn, "trash");
    }
  }

  doc.transact().encode_diff_v1(&sv_before)
}

#[test]
fn test_diffing() {
  let doc = Doc::new();
  let text = doc.get_or_insert_text("test");
  let update1 = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 0, "ABC");
    tx.encode_update_v1()
  };
  let state_vector = get_state_vector(&update1).unwrap();

  let full_data = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 3, "DEF");
    tx.encode_update_v1()
  };

  let diff = get_missing_diff(&full_data, &state_vector).expect("Diff failed");

  let client_doc = Doc::new();
  let _client_text = client_doc.get_or_insert_text("test");
  {
    let mut tx = client_doc.transact_mut();
    tx.apply_update(Update::decode_v1(&diff).unwrap())
      .expect("apply yjs update");
  }

  assert!(!diff.is_empty());
}

#[test]
fn test_initial_workspace_doc() {
  let update = create_initial_workspace_doc("Test Workspace");
  assert!(!update.is_empty());

  // Apply to a fresh doc and verify structure
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(&update).unwrap())
      .expect("apply yjs update");
  }

  let txn = doc.transact();
  // Verify name
  let name = meta.get(&txn, "name").unwrap();
  assert_eq!(name.to_string(&txn), "Test Workspace");
  // Verify pages array exists (YArray variant)
  let pages = meta.get(&txn, "pages").unwrap();
  match pages {
    yrs::Out::YArray(_) => {} // expected
    other => panic!("expected YArray, got: {:?}", other),
  }
  assert_eq!(
    meta.get(&txn, "docKindProjectionVersion"),
    Some(yrs::Out::Any(yrs::Any::from(1.0_f64))),
    "new workspace root must declare docKindProjectionVersion = 1"
  );
}

#[test]
fn test_system_doc_kind_projection_and_duplicate_reconciliation() {
  let initial = create_initial_workspace_doc("Kinds Workspace");
  let add = add_pages_to_root_doc_with_kinds(
    std::slice::from_ref(&initial),
    &[
      ("page-content".into(), "Ordinary".into(), None),
      ("page-template".into(), "Template".into(), Some("template")),
      ("page-overview".into(), "Overview".into(), Some("overview")),
    ],
  )
  .expect("add pages with kinds");
  let merged = merge_updates(vec![initial, add]).expect("merge root");

  let entries = extract_page_trash_state(&merged).expect("extract entries");
  let by_id: std::collections::HashMap<_, _> = entries.into_iter().map(|e| (e.id.clone(), e)).collect();
  assert_eq!(by_id["page-content"].system_doc_kind, None);
  assert_eq!(by_id["page-template"].system_doc_kind.as_deref(), Some("template"));
  assert_eq!(by_id["page-overview"].system_doc_kind.as_deref(), Some("overview"));
  assert!(!by_id["page-template"].has_system_doc_kind_conflict);

  // Batched Stage-2 root projection reconciles version, rootOverviewDocId, and systemDocKind idempotently.
  let expected_kinds = HashMap::from([
    ("page-content".to_string(), None),
    ("page-template".to_string(), Some("template".to_string())),
    ("page-overview".to_string(), Some("overview".to_string())),
  ]);
  let batched = reconcile_root_doc_kind_and_overview_projection(&merged, &expected_kinds, Some("page-overview"))
    .expect("batched root projection");
  assert!(!batched.is_empty());
  let with_root_overview = merge_updates(vec![merged.clone(), batched]).expect("merge root overview");
  let batched_noop =
    reconcile_root_doc_kind_and_overview_projection(&with_root_overview, &expected_kinds, Some("page-overview"))
      .expect("batched root projection noop");
  assert!(
    batched_noop.is_empty(),
    "converged root projection must emit empty diff"
  );
  let cleared = reconcile_root_doc_kind_and_overview_projection(&with_root_overview, &expected_kinds, None)
    .expect("clear rootOverviewDocId");
  assert!(!cleared.is_empty());

  // Honest state produces an empty reconciliation diff (zero writes).
  let noop = reconcile_root_pages_system_doc_kind(
    &merged,
    &[
      ("page-content".into(), None),
      ("page-template".into(), Some("template")),
    ],
  )
  .expect("reconcile noop");
  assert!(noop.is_empty(), "honest root state must produce empty diff");

  // Simulate a spoofed client push: inject `docKind = "mermaid"` alongside a
  // duplicate `meta.pages` entry with drifted `systemDocKind` on `page-template`
  // and spoofed `systemDocKind = "overview"` on `page-content`.
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  {
    let mut txn = doc.transact_mut();
    txn.apply_update(Update::decode_v1(&merged).unwrap()).unwrap();
    let yrs::Out::YArray(pages) = meta.get(&txn, "pages").unwrap() else {
      panic!("pages array missing");
    };
    for item in pages.iter(&txn).collect::<Vec<_>>() {
      if let yrs::Out::YMap(page) = item
        && let Some(yrs::Out::Any(yrs::Any::String(id))) = page.get(&txn, "id")
        && id.as_ref() == "page-content"
      {
        page.insert(&mut txn, "docKind", yrs::Any::String("mermaid".into()));
        page.insert(&mut txn, "systemDocKind", yrs::Any::String("overview".into()));
      }
    }
    pages.push_back(
      &mut txn,
      yrs::MapPrelim::from([
        ("id".to_string(), yrs::Any::String("page-template".into())),
        ("title".to_string(), yrs::Any::String("Duplicate".into())),
        ("systemDocKind".to_string(), yrs::Any::String("content".into())),
      ]),
    );
  }
  let spoofed = doc.transact().encode_state_as_update_v1(&yrs::StateVector::default());
  let extracted_spoofed = extract_page_trash_state(&spoofed).expect("extract spoofed");
  let spoofed_map: std::collections::HashMap<_, _> = extracted_spoofed.into_iter().map(|e| (e.id.clone(), e)).collect();
  assert!(
    spoofed_map["page-template"].has_system_doc_kind_conflict,
    "duplicate disagreeing systemDocKind entries must flag conflict"
  );
  assert_eq!(spoofed_map["page-content"].system_doc_kind.as_deref(), Some("overview"));

  let fix = reconcile_root_pages_system_doc_kind(
    &spoofed,
    &[
      ("page-content".into(), None),
      ("page-template".into(), Some("template")),
    ],
  )
  .expect("reconcile spoofed");
  assert!(!fix.is_empty());
  let fixed = merge_updates(vec![spoofed, fix]).expect("merge fix");

  // Verify every entry converged AND Mermaid's `docKind` remained untouched.
  let check_doc = Doc::new();
  let check_meta = check_doc.get_or_insert_map("meta");
  check_doc
    .transact_mut()
    .apply_update(Update::decode_v1(&fixed).unwrap())
    .unwrap();
  let txn = check_doc.transact();
  let yrs::Out::YArray(pages) = check_meta.get(&txn, "pages").unwrap() else {
    panic!("pages missing");
  };
  let mut template_count = 0;
  for item in pages.iter(&txn) {
    let yrs::Out::YMap(page) = item else { continue };
    let Some(yrs::Out::Any(yrs::Any::String(id))) = page.get(&txn, "id") else {
      continue;
    };
    if id.as_ref() == "page-content" {
      assert_eq!(page.get(&txn, "systemDocKind"), None);
      assert_eq!(
        page.get(&txn, "docKind"),
        Some(yrs::Out::Any(yrs::Any::String("mermaid".into()))),
        "Mermaid/BPMN docKind must never be modified"
      );
    } else if id.as_ref() == "page-template" {
      template_count += 1;
      assert_eq!(
        page.get(&txn, "systemDocKind"),
        Some(yrs::Out::Any(yrs::Any::String("template".into()))),
        "every duplicate entry must converge to template"
      );
    }
  }
  assert_eq!(template_count, 2);
}

// ─── P101-TIMESTAMP: Delete set preservation ────────────────────────────────

/// P101-TIMESTAMP: merge_updates must preserve CRDT delete sets.
///
/// When items are deleted from a YArray (e.g. pages removed from `meta.pages`),
/// the delete set must survive the merge process. If it is dropped, deleted
/// items are resurrected — causing phantom documents with stale timestamps
/// to appear in the client's doc list.
#[test]
fn inv_p101_merge_preserves_delete_set() {
  // Step 1: Create a doc with 2 items in an array, then delete one.
  let doc = Doc::new();
  let arr = doc.get_or_insert_array("items");

  // Capture each transaction as a separate update.
  let upd1 = {
    let mut tx = doc.transact_mut();
    arr.push_back(&mut tx, "item_a");
    arr.push_back(&mut tx, "item_b");
    tx.encode_update_v1()
  };
  assert_eq!(arr.len(&doc.transact()), 2);

  let upd2 = {
    let mut tx = doc.transact_mut();
    arr.remove(&mut tx, 1); // delete "item_b"
    tx.encode_update_v1()
  };
  assert_eq!(arr.len(&doc.transact()), 1);

  // Step 2: Merge the two updates using our merge_updates function.
  let merged = merge_updates(vec![upd1, upd2]).expect("merge should succeed");

  // Step 3: Apply merged binary to a fresh doc — the array MUST contain
  // exactly 1 item. If the delete set was dropped, it will contain 2.
  let fresh = Doc::new();
  let fresh_arr = fresh.get_or_insert_array("items");
  {
    let mut tx = fresh.transact_mut();
    tx.apply_update(Update::decode_v1(&merged).unwrap())
      .expect("apply yjs update");
  }

  let len = fresh_arr.len(&fresh.transact());
  assert_eq!(
    len, 1,
    "merge_updates must preserve delete set: expected 1 item but got {} (deleted item resurrected)",
    len
  );
}

/// P101-TIMESTAMP: merge_updates must preserve delete set for YMap entries in YArray.
///
/// Simulates the real-world scenario: workspace root doc has `meta.pages`
/// (YArray of YMap). A page is added then removed. After merge, the removed
/// page must NOT reappear.
#[test]
fn inv_p101_merge_preserves_delete_set_ymap_in_yarray() {
  use yrs::Map as _;

  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");

  // Transaction 1: create pages array and add two pages
  let upd1 = {
    let mut tx = doc.transact_mut();
    let pages = meta.insert(&mut tx, "pages", yrs::ArrayPrelim::default());
    let page1 = yrs::MapPrelim::from([
      (String::from("id"), Any::String("page1".into())),
      (String::from("createDate"), Any::from(1775170563828.0)),
    ]);
    pages.push_back(&mut tx, page1);
    let page2 = yrs::MapPrelim::from([
      (String::from("id"), Any::String("page2".into())),
      (String::from("createDate"), Any::from(1775232588194.0)),
    ]);
    pages.push_back(&mut tx, page2);
    tx.encode_update_v1()
  };

  // Transaction 2: delete second page
  let upd2 = {
    let pages = {
      let tx = doc.transact();
      match meta.get(&tx, "pages") {
        Some(yrs::Out::YArray(arr)) => arr,
        _ => panic!("pages should be YArray"),
      }
    };
    let mut tx = doc.transact_mut();
    pages.remove(&mut tx, 1);
    tx.encode_update_v1()
  };
  assert_eq!(
    {
      let tx = doc.transact();
      match meta.get(&tx, "pages") {
        Some(yrs::Out::YArray(arr)) => arr.len(&tx),
        _ => 0,
      }
    },
    1
  );

  // Merge
  let merged = merge_updates(vec![upd1, upd2]).expect("merge should succeed");

  // Apply to fresh doc
  let fresh = Doc::new();
  let fresh_meta = fresh.get_or_insert_map("meta");
  {
    let mut tx = fresh.transact_mut();
    tx.apply_update(Update::decode_v1(&merged).unwrap())
      .expect("apply yjs update");
  }

  let tx = fresh.transact();
  let pages_val = fresh_meta.get(&tx, "pages");
  match pages_val {
    Some(yrs::Out::YArray(pages_ref)) => {
      let len = pages_ref.len(&tx);
      assert_eq!(
        len, 1,
        "deleted page must not reappear after merge: expected 1 page but got {}",
        len
      );
      // Verify it's the correct page
      if let Some(yrs::Out::YMap(page)) = pages_ref.get(&tx, 0)
        && let Some(yrs::Out::Any(Any::String(id))) = page.get(&tx, "id")
      {
        assert_eq!(id.as_ref(), "page1", "surviving page should be page1");
      }
    }
    other => {
      // Dump all meta keys for diagnosis
      let keys: Vec<String> = fresh_meta.keys(&tx).map(|k| k.to_string()).collect();
      panic!(
        "pages should be a YArray but got {:?}. meta keys: {:?}",
        other.as_ref().map(std::mem::discriminant),
        keys
      );
    }
  }
}

/// P101-TIMESTAMP: merge_updates must preserve delete set using real-world
/// Yjs update payloads from the JS client.
///
/// These 4 updates create `meta.pages` with 2 YMap entries, then delete
/// the second. After merge, only 1 page must remain.
#[test]
fn inv_p101_merge_preserves_delete_set_real_payloads() {
  fn from_hex(s: &str) -> Vec<u8> {
    (0..s.len())
      .step_by(2)
      .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
      .collect()
  }
  let payloads: Vec<Vec<u8>> = vec![
    from_hex("0101c2c5b6e10d002701046d6574610570616765730000"),
    from_hex(
      "0103c2c5b6e10d010700c2c5b6e10d00012800c2c5b6e10d0102696401770570616765312800c2c5b6e10d010a63726561746544617465017b4271f71fb045000000",
    ),
    from_hex(
      "0103c2c5b6e10d0487c2c5b6e10d01012800c2c5b6e10d0402696401770570616765322800c2c5b6e10d040a63726561746544617465017b42a1f71fb304200000",
    ),
    from_hex("0001c2c5b6e10d010403"),
  ];

  // Verify: apply sequentially — should yield 1 page
  {
    let doc = Doc::new();
    for p in &payloads {
      let mut tx = doc.transact_mut();
      tx.apply_update(Update::decode_v1(p).unwrap())
        .expect("apply yjs update");
    }
    let meta = doc.get_or_insert_map("meta");
    let tx = doc.transact();
    if let Some(yrs::Out::YArray(pages)) = meta.get(&tx, "pages") {
      assert_eq!(pages.len(&tx), 1, "sequential apply should yield 1 page");
    }
  }

  // Test: merge_updates then apply — must also yield 1 page
  let merged = merge_updates(payloads).expect("merge should succeed");
  let fresh = Doc::new();
  let fresh_meta = fresh.get_or_insert_map("meta");
  {
    let mut tx = fresh.transact_mut();
    tx.apply_update(Update::decode_v1(&merged).unwrap())
      .expect("apply yjs update");
  }
  let tx = fresh.transact();
  match fresh_meta.get(&tx, "pages") {
    Some(yrs::Out::YArray(pages)) => {
      let len = pages.len(&tx);
      assert_eq!(
        len, 1,
        "merge_updates must preserve delete set: expected 1 page but got {} (deleted page resurrected)",
        len
      );
      if let Some(yrs::Out::YMap(page)) = pages.get(&tx, 0)
        && let Some(yrs::Out::Any(Any::String(id))) = page.get(&tx, "id")
      {
        assert_eq!(id.as_ref(), "page1", "surviving page should be page1");
      }
    }
    other => panic!(
      "pages should be a YArray, got {:?}",
      other.as_ref().map(std::mem::discriminant)
    ),
  }
}

// ─── P28 Invariant Tests ───────────────────────────────────────────────────

#[test]
fn inv_p28_10_merge_deterministic() {
  let doc = Doc::new();
  let text = doc.get_or_insert_text("t");
  let u1 = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 0, "Hello");
    tx.encode_update_v1()
  };
  let u2 = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 5, " World");
    tx.encode_update_v1()
  };

  let result_a = merge_updates(vec![u1.clone(), u2.clone()]).unwrap();
  let result_b = merge_updates(vec![u1, u2]).unwrap();
  assert_eq!(result_a, result_b, "merge_updates must be deterministic");
}

#[test]
fn inv_p28_11_merge_empty_inputs() {
  let empty = merge_updates(vec![]).unwrap();
  assert!(!empty.is_empty(), "empty merge must return valid binary");

  let with_empties = merge_updates(vec![vec![], vec![]]).unwrap();
  assert!(
    !with_empties.is_empty(),
    "merge of empty updates must return valid binary"
  );
}

#[test]
fn inv_p28_12_merge_yrs_interop() {
  let doc = Doc::new();
  let text = doc.get_or_insert_text("x");
  let u1 = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 0, "ABC");
    tx.encode_update_v1()
  };
  let u2 = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 3, "DEF");
    tx.encode_update_v1()
  };

  let merged = merge_updates(vec![u1, u2]).unwrap();

  // Must be decodable by yrs
  let verify_doc = Doc::new();
  let verify_text = verify_doc.get_or_insert_text("x");
  {
    let mut tx = verify_doc.transact_mut();
    tx.apply_update(Update::decode_v1(&merged).expect("yrs must decode codec output"))
      .expect("apply yjs update");
  }
  let content = verify_text.get_string(&verify_doc.transact());
  assert!(
    content.contains("ABC"),
    "merged content must contain ABC, got: {content}"
  );
  assert!(
    content.contains("DEF"),
    "merged content must contain DEF, got: {content}"
  );
}

#[test]
fn inv_p28_20_state_vector_deterministic() {
  let doc = Doc::new();
  let text = doc.get_or_insert_text("t");
  let update = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 0, "test data");
    tx.encode_update_v1()
  };

  let sv_a = get_state_vector(&update).unwrap();
  let sv_b = get_state_vector(&update).unwrap();
  assert_eq!(sv_a, sv_b, "get_state_vector must be deterministic");
}

#[test]
fn inv_p28_21_state_vector_yrs_interop() {
  let doc = Doc::new();
  let text = doc.get_or_insert_text("t");
  let update = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 0, "interop test");
    tx.encode_update_v1()
  };

  let sv_bytes = get_state_vector(&update).unwrap();
  // Must be decodable by yrs
  let sv = yrs::StateVector::decode_v1(&sv_bytes).expect("yrs must decode codec state vector");
  assert!(!sv.is_empty(), "state vector must not be empty");
}

#[test]
fn inv_p28_30_diff_deterministic() {
  let doc = Doc::new();
  let text = doc.get_or_insert_text("t");
  let full = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 0, "full content");
    tx.encode_update_v1()
  };
  let sv = get_state_vector(&{
    let d = Doc::new();
    let t = d.get_or_insert_text("t");
    let mut tx = d.transact_mut();
    t.insert(&mut tx, 0, "part");
    tx.encode_update_v1()
  })
  .unwrap();

  let diff_a = get_missing_diff(&full, &sv).unwrap();
  let diff_b = get_missing_diff(&full, &sv).unwrap();
  assert_eq!(diff_a, diff_b, "get_missing_diff must be deterministic");
}

#[test]
fn inv_p28_31_diff_yrs_decodable() {
  let doc = Doc::new();
  let text = doc.get_or_insert_text("t");
  let update = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 0, "test data for diff");
    tx.encode_update_v1()
  };

  let diff = get_missing_diff(&update, &[0]).unwrap();
  // Must be decodable by yrs
  let decoded = Update::decode_v1(&diff);
  assert!(decoded.is_ok(), "yrs must decode codec diff: {:?}", decoded.err());
}

#[test]
fn inv_p28_32_diff_completeness() {
  // Create two updates from the same doc
  let doc = Doc::new();
  let text = doc.get_or_insert_text("content");
  let u1 = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 0, "Hello ");
    tx.encode_update_v1()
  };
  let sv_after_u1 = get_state_vector(&u1).unwrap();
  let full = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 6, "World");
    tx.encode_update_v1()
  };
  let merged_full = merge_updates(vec![u1.clone(), full]).unwrap();

  // Diff: what does a client with u1 need to catch up?
  let diff = get_missing_diff(&merged_full, &sv_after_u1).unwrap();

  // Apply u1 + diff to a fresh doc — must contain full content
  let verify = Doc::new();
  let vtext = verify.get_or_insert_text("content");
  {
    let mut tx = verify.transact_mut();
    tx.apply_update(Update::decode_v1(&u1).unwrap())
      .expect("apply yjs update");
    tx.apply_update(Update::decode_v1(&diff).unwrap())
      .expect("apply yjs update");
  }
  let content = vtext.get_string(&verify.transact());
  assert!(
    content.contains("Hello"),
    "diff must complete the document, got: {content}"
  );
  assert!(content.contains("World"), "diff must include new data, got: {content}");
}

/// YJS-RV-01b: delete-only updates must be transported by get_missing_diff.
#[test]
fn inv_yjs_rv01_diff_transports_deletions() {
  let doc = Doc::new();
  let text = doc.get_or_insert_text("t");

  // Phase 1: insert text
  let u1 = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 0, "ABCDEF");
    tx.encode_update_v1()
  };
  let sv_after_insert = get_state_vector(&u1).unwrap();

  // Phase 2: delete some characters (produces a delete-set update)
  let u2 = {
    let mut tx = doc.transact_mut();
    text.remove_range(&mut tx, 2, 2); // remove "CD"
    tx.encode_update_v1()
  };

  let merged = merge_updates(vec![u1.clone(), u2]).unwrap();
  let diff = get_missing_diff(&merged, &sv_after_insert).unwrap();

  // Apply u1 + diff to a fresh doc — must reflect the deletion
  let verify = Doc::new();
  let vtext = verify.get_or_insert_text("t");
  {
    let mut tx = verify.transact_mut();
    tx.apply_update(Update::decode_v1(&u1).unwrap())
      .expect("apply yjs update");
    tx.apply_update(Update::decode_v1(&diff).unwrap())
      .expect("apply yjs update");
  }
  let result = vtext.get_string(&verify.transact());
  assert_eq!(result, "ABEF", "diff must include deletion, got: {result}");
}

/// YJS-RV-01c: apply(base + diff) produces the same visible state as full update.
#[test]
fn inv_yjs_rv01_diff_plus_base_equals_full() {
  let doc = Doc::new();
  let text = doc.get_or_insert_text("t");

  let u1 = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 0, "Hello ");
    tx.encode_update_v1()
  };
  let sv1 = get_state_vector(&u1).unwrap();

  let _u2 = {
    let mut tx = doc.transact_mut();
    text.insert(&mut tx, 6, "World");
    tx.encode_update_v1()
  };
  let _u3 = {
    let mut tx = doc.transact_mut();
    text.remove_range(&mut tx, 5, 1); // remove space
    tx.encode_update_v1()
  };

  let full = {
    let tx = doc.transact();
    tx.encode_state_as_update_v1(&yrs::StateVector::default())
  };

  let diff = get_missing_diff(&full, &sv1).unwrap();

  // Apply u1 + diff to fresh doc
  let via_diff = Doc::new();
  let vt1 = via_diff.get_or_insert_text("t");
  {
    let mut tx = via_diff.transact_mut();
    tx.apply_update(Update::decode_v1(&u1).unwrap())
      .expect("apply yjs update");
    tx.apply_update(Update::decode_v1(&diff).unwrap())
      .expect("apply yjs update");
  }

  // Apply full to another fresh doc
  let via_full = Doc::new();
  let vt2 = via_full.get_or_insert_text("t");
  {
    let mut tx = via_full.transact_mut();
    tx.apply_update(Update::decode_v1(&full).unwrap())
      .expect("apply yjs update");
  }

  let s1 = vt1.get_string(&via_diff.transact());
  let s2 = vt2.get_string(&via_full.transact());
  assert_eq!(s1, s2, "base+diff must equal full update: diff='{s1}' full='{s2}'");
}

// ─── Inline Formatting Tests ─────────────────────────────────────────────

#[test]
fn snapshot_block_import_emits_collaborative_children_arrays() {
  let source = serde_json::from_value::<Vec<PortableSnapshotBlock>>(serde_json::json!([
    {
      "id": "page",
      "flavour": "affine:page",
      "children": ["note"],
      "props": { "title": "Imported page" }
    },
    {
      "id": "note",
      "flavour": "affine:note",
      "children": ["paragraph", "linked"],
      "props": {}
    },
    {
      "id": "paragraph",
      "flavour": "affine:paragraph",
      "children": [],
      "props": { "text": "Imported text" }
    },
    {
      "id": "linked",
      "flavour": "affine:embed-linked-doc",
      "children": [],
      "props": { "pageId": "target" }
    }
  ]))
  .expect("portable snapshot blocks");
  let update = snapshot_blocks_to_yjs(&source).expect("encode snapshot blocks");

  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(&update).expect("decode snapshot update"))
      .expect("apply snapshot update");
  }

  let txn = doc.transact();
  for (block_id, expected_children) in [
    ("page", vec!["note"]),
    ("note", vec!["paragraph", "linked"]),
    ("paragraph", Vec::new()),
    ("linked", Vec::new()),
  ] {
    let yrs::Out::YMap(block) = blocks.get(&txn, block_id).expect("imported block") else {
      panic!("snapshot block {block_id} must be a Y.Map");
    };
    let yrs::Out::YArray(children) = block.get(&txn, "sys:children").expect("canonical children property") else {
      panic!("snapshot block {block_id} children must be a Y.Array");
    };
    let actual_children = children
      .iter(&txn)
      .map(|child| match child {
        yrs::Out::Any(yrs::Any::String(child)) => child.to_string(),
        other => panic!("snapshot child must be a string, got {other:?}"),
      })
      .collect::<Vec<_>>();
    assert_eq!(actual_children, expected_children);
  }

  let yrs::Out::YMap(page) = blocks.get(&txn, "page").expect("page block") else {
    panic!("page block must be a Y.Map");
  };
  assert!(
    matches!(page.get(&txn, "prop:title"), Some(yrs::Out::YText(_))),
    "root title must be a collaborative Y.Text"
  );
  let yrs::Out::YMap(paragraph) = blocks.get(&txn, "paragraph").expect("paragraph block") else {
    panic!("paragraph block must be a Y.Map");
  };
  assert!(
    matches!(paragraph.get(&txn, "prop:text"), Some(yrs::Out::YText(_))),
    "paragraph text must be a collaborative Y.Text"
  );
  let yrs::Out::YMap(linked) = blocks.get(&txn, "linked").expect("linked block") else {
    panic!("linked block must be a Y.Map");
  };
  assert!(matches!(
    linked.get(&txn, "sys:flavour"),
    Some(yrs::Out::Any(yrs::Any::String(flavour))) if flavour.as_ref() == "myoxus:embed-linked-doc"
  ));
}

#[test]
fn snapshot_block_import_preserves_rich_text_versions_and_surface_storage() {
  let mut source = vec![
    PortableSnapshotBlock {
      id: "page".into(),
      flavour: "myoxus:page".into(),
      version: Some(2),
      props: serde_json::from_value(serde_json::json!({"title": "Native source"})).unwrap(),
      children: vec!["note".into(), "surface".into()],
    },
    PortableSnapshotBlock {
      id: "note".into(),
      flavour: "myoxus:note".into(),
      version: None,
      props: Default::default(),
      children: vec!["paragraph".into(), "table".into(), "callout".into()],
    },
    PortableSnapshotBlock {
      id: "paragraph".to_string(),
      flavour: "affine:paragraph".to_string(),
      version: Some(1),
      props: serde_json::from_value(serde_json::json!({
        "text": {
          "$blocksuite:internal:text$": true,
          "delta": [
            { "insert": "Übersicht {{input.subject}}", "attributes": { "bold": true } },
            { "insert": " link", "attributes": { "link": "https://example.com" } }
          ]
        },
        "style": { "tones": ["neutral"], "empty": {}, "nested": [{"enabled": true}] },
        "repeat": { "source": "input.members", "alias": "member" },
        "boxed": { "$virgultum:internal:native$": true, "value": { "options": ["open", null] } }
      }))
      .expect("paragraph props"),
      children: Vec::new(),
    },
    serde_json::from_value(serde_json::json!({
      "id": "callout", "flavour": "myoxus:callout", "version": 1,
      "props": { "text": "{{actor.name}}", "icon": {"type":"emoji","unicode":"⚠️"} }
    })).unwrap(),
    serde_json::from_value(serde_json::json!({
      "id": "table", "flavour": "myoxus:table", "version": 1,
      "props": {
        "headerRows": 1, "appearance": "ruled", "density": "compact",
        "columns": {
          "role": {"columnId":"role","order":"a0","width":240,"textAlign":"left"},
          "value": {"columnId":"value","order":"a1","width":120,"textAlign":"center"}
        },
        "rows": { "header":{"rowId":"header","order":"a0"}, "body":{"rowId":"body","order":"a1"} },
        "cells": {
          "header:role":{"text":{"$virgultum:internal:text$":true,"delta":[{"insert":"Role","attributes":{"bold":true}}]}},
          "body:value":{"text":{"$virgultum:internal:text$":true,"delta":[{"insert":"{{input.score}}"}]}}
        }
      }
    })).unwrap(),
    PortableSnapshotBlock {
      id: "surface".to_string(),
      flavour: "affine:surface".to_string(),
      version: Some(5),
      props: serde_json::from_value(serde_json::json!({
        "elements": {
          "shape": {
            "id": "shape",
            "type": "shape",
            "text": {
              "affine:surface:text": true,
              "delta": [{ "insert": "Canvas label" }]
            },
            "geometry": {
              "affine:surface:ymap": true,
              "json": { "x": 10, "options": [true, null] }
            }
          }
        }
      }))
      .expect("surface props"),
      children: Vec::new(),
    },
  ];
  source
    .iter_mut()
    .find(|block| block.id == "note")
    .unwrap()
    .children
    .push("directory".into());
  source.push(PortableSnapshotBlock {
    id: "directory".into(), flavour: "myoxus:document-index".into(), version: Some(1),
    props: serde_json::json!({ "title": "Knowledge pages", "view": "table", "displayProperties": ["system:title", "system:responsible"], "query": { "folderId": "services", "subtree": true, "tagIds": [], "matchAllTags": false, "filters": [] } }).as_object().unwrap().clone(), children: Vec::new(),
  });
  let canonical_update = snapshot_blocks_to_yjs(&source).expect("encode canonical snapshot blocks");
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  let creation = doc.get_or_insert_map("meta");
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(&canonical_update).expect("decode snapshot update"))
      .expect("apply snapshot update");
    creation.insert(&mut txn, "pageCreationId", "source-id");
    creation.insert(&mut txn, "pageCreationIntent", "native-editor-create");
    let Some(yrs::Out::YMap(callout)) = blocks.get(&txn, "callout") else {
      panic!("callout fixture");
    };
    callout.insert(
      &mut txn,
      "prop:icon",
      Any::from_json(r#"{"type":"emoji","unicode":"⚠️"}"#).unwrap(),
    );
    let Some(yrs::Out::YMap(table)) = blocks.get(&txn, "table") else {
      panic!("table fixture");
    };
    table.insert(&mut txn, "prop:comments", Any::Undefined);
    table.insert(&mut txn, "prop:textAlign", Any::Undefined);
  }
  let update = doc.transact().encode_state_as_update_v1(&StateVector::default());
  let txn = doc.transact();
  let yrs::Out::YMap(paragraph) = blocks.get(&txn, "paragraph").expect("paragraph") else {
    panic!("paragraph must be a Y.Map");
  };
  assert!(matches!(
    paragraph.get(&txn, "sys:version"),
    Some(yrs::Out::Any(yrs::Any::Number(version))) if version.as_f64() == Some(1.0)
  ));
  let yrs::Out::YText(text) = paragraph.get(&txn, "prop:text").expect("paragraph text") else {
    panic!("paragraph text must be a Y.Text");
  };
  let chunks = text.diff(&txn, YChange::identity);
  assert_eq!(chunks.len(), 2);
  assert_eq!(text.get_string(&txn), "Übersicht {{input.subject}} link");
  assert!(matches!(
    chunks[0].attributes.as_deref().and_then(|attrs| attrs.get("bold")),
    Some(Any::Bool(true))
  ));
  assert!(paragraph.get(&txn, "prop:style.tones").is_none());
  let yrs::Out::YMap(style) = paragraph.get(&txn, "prop:style").expect("native nested object") else {
    panic!("normal block properties must use SyncController's shared map");
  };
  let yrs::Out::YArray(tones) = style.get(&txn, "tones").expect("nested shared array") else {
    panic!("style tones must remain a collaborative Y.Array");
  };
  assert_eq!(tones.len(&txn), 1);

  let yrs::Out::YMap(surface) = blocks.get(&txn, "surface").expect("surface") else {
    panic!("surface must be a Y.Map");
  };
  assert!(matches!(
    surface.get(&txn, "sys:version"),
    Some(yrs::Out::Any(yrs::Any::Number(version))) if version.as_f64() == Some(5.0)
  ));
  let yrs::Out::YMap(boxed) = surface.get(&txn, "prop:elements").expect("boxed elements") else {
    panic!("surface elements must use Boxed storage");
  };
  assert!(matches!(
    boxed.get(&txn, "type"),
    Some(yrs::Out::Any(yrs::Any::String(marker))) if marker.as_ref() == "$virgultum:internal:native$"
  ));
  let yrs::Out::YMap(elements) = boxed.get(&txn, "value").expect("surface element map") else {
    panic!("boxed surface value must be a Y.Map");
  };
  let yrs::Out::YMap(shape) = elements.get(&txn, "shape").expect("surface shape") else {
    panic!("surface element must be a Y.Map");
  };
  assert!(matches!(shape.get(&txn, "text"), Some(yrs::Out::YText(_))));

  let exported = document_to_snapshot(&update, "source-id", "Native source").expect("capture native source");
  let exported_blocks: Vec<PortableSnapshotBlock> = serde_json::from_value(exported["blocks"].clone()).unwrap();
  let reimported = snapshot_blocks_to_yjs(&exported_blocks).expect("reconstruct editable native content");
  // The independent fixture retains every expected property and mark, while
  // raw icons and unset defaults normalize to its editable representation.
  assert!(native_documents_have_same_content(&canonical_update, &reimported).expect("full native content fidelity"));
  assert_eq!(
    exported_blocks
      .iter()
      .map(|block| (&block.id, &block.children))
      .collect::<std::collections::BTreeMap<_, _>>(),
    source
      .iter()
      .map(|block| (&block.id, &block.children))
      .collect::<std::collections::BTreeMap<_, _>>()
  );
  let exported_again = document_to_snapshot(&reimported, "source-id", "Native source").unwrap();
  assert_eq!(
    exported_again, exported,
    "all logical values and text/native markers survive editable collection normalization"
  );
  let definitions = document_index::inspect(&reimported).unwrap();
  assert_eq!(definitions.len(), 1);
  assert_eq!(definitions[0].query["folderId"], "services");
  assert_eq!(definitions[0].view.as_deref(), Some("table"));
  let output = document_index::project(
    &reimported,
    &[(
      definitions[0].clone(),
      document_index::Output::Table {
        headers: vec!["Title".into(), "Responsible".into()],
        rows: vec![vec![
          ("Resolved <page>".into(), Some("/workspace/source/target".into())),
          ("Current owner".into(), None),
        ]],
      },
    )],
  )
  .unwrap();
  assert!(document_index::inspect(&output).unwrap().is_empty());
  let reading = extract_text_from_yjs(&output).unwrap();
  assert!(reading.markdown.contains(r"Resolved \<page>"), "{}", reading.markdown);
  assert!(reading.markdown.contains("/workspace/source/target"));
  assert!(reading.markdown.contains("Responsible") && reading.markdown.contains("Current owner"));
  assert_eq!(document_index::inspect(&reimported).unwrap(), definitions);
}

#[test]
fn imported_workspace_page_preserves_source_timestamps() {
  let timestamp = 1_710_000_000_123_i64;
  let update = create_imported_workspace_doc(
    "Imported workspace",
    &[ImportedWorkspacePage {
      id: "document".to_string(),
      title: "Document".to_string(),
      mode: "page".to_string(),
      parent_id: None,
      order: "a0".to_string(),
      created_at_ms: timestamp,
      updated_at_ms: timestamp,
      is_trashed: false,
      system_doc_kind: None,
    }],
  );
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(&update).expect("decode workspace metadata"))
      .expect("apply workspace metadata");
  }
  let txn = doc.transact();
  let yrs::Out::YArray(pages) = meta.get(&txn, "pages").expect("workspace pages") else {
    panic!("workspace pages must be a Y.Array");
  };
  let yrs::Out::YMap(page) = pages.iter(&txn).next().expect("imported page") else {
    panic!("imported page must be a Y.Map");
  };
  assert!(matches!(
    page.get(&txn, "createDate"),
    Some(yrs::Out::Any(Any::Number(value))) if value.as_f64() == Some(timestamp as f64)
  ));
  assert!(matches!(
    page.get(&txn, "updatedDate"),
    Some(yrs::Out::Any(Any::Number(value))) if value.as_f64() == Some(timestamp as f64)
  ));
}

#[test]
fn legacy_database_rewrite_retains_a_collaborative_children_array() {
  let source = serde_json::from_value::<Vec<PortableSnapshotBlock>>(serde_json::json!([
    {
      "id": "database",
      "flavour": "affine:database",
      "children": ["row"],
      "props": {
        "databaseId": "legacy-database",
        "title": "Legacy database",
        "columns": [],
        "views": [],
        "cells": {
          "row": {
            "status": { "columnId": "status", "value": "Open" }
          }
        }
      }
    },
    {
      "id": "row",
      "flavour": "affine:paragraph",
      "children": [],
      "props": { "text": "Legacy row" }
    }
  ]))
  .expect("portable Database snapshot blocks");
  let source_update = snapshot_blocks_to_yjs(&source).expect("encode legacy Database blocks");
  let extracted = extract_legacy_database_blocks(&source_update).expect("extract legacy Database cells");
  assert_eq!(
    extracted[0].cells["row"]["status"]["value"], "Open",
    "flat Virgultum property paths must reconstruct the portable nested Cell payload"
  );
  let rewritten = rewrite_legacy_database_references(
    &source_update,
    &[LegacyDatabaseReferenceRewrite {
      block_id: "database".to_string(),
      server_database_id: Uuid::new_v4(),
      server_view_id: Some(Uuid::new_v4()),
    }],
  )
  .expect("rewrite legacy Database reference");

  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(&rewritten.full_state).expect("decode rewritten state"))
      .expect("apply rewritten state");
  }
  let txn = doc.transact();
  let yrs::Out::YMap(database) = blocks.get(&txn, "database").expect("Database reference") else {
    panic!("Database reference must be a Y.Map");
  };
  let yrs::Out::YArray(children) = database.get(&txn, "sys:children").expect("Database children") else {
    panic!("Database reference children must be a Y.Array");
  };
  assert_eq!(children.len(&txn), 0);
  assert!(blocks.get(&txn, "row").is_none(), "legacy row block must be removed");
}

// ─── Comprehensive Markdown Conversion Tests ──────────────────────────────

// ─── GFM Table Tests ──────────────────────────────────────────────────

// ─── Nested List Tests (P49-B-07) ──────────────────────────────────────

// ─── YouTube Embed Tests (P49-B-10) ───────────────────────────────────

// ─── P49-C-05: Edge Case Tests ─────────────────────────────────────────

// ─── P51-D-07: Bidirectional Roundtrip Test ──────────────────────────────

// ─── P49-B-10: YouTube Embed Tests ────────────────────────────────────

// ─── P101-TIMESTAMP: Diff must preserve large numeric values ─────────────

/// P101-TIMESTAMP: get_missing_diff must preserve Int53/Float64 values
/// like millisecond timestamps (e.g. createDate = 1775388290315).
///
/// Root cause: the old codec-based get_missing_diff truncated large
/// numbers during encode, producing values like 1566797067 from
/// 1775388290315 — which the client displayed as "19. Jan. 1970".
#[test]
fn inv_p101_diff_preserves_large_numbers() {
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  let u1 = {
    let mut tx = doc.transact_mut();
    meta.insert(&mut tx, "name", "Test");
    meta.insert(&mut tx, "pages", yrs::ArrayPrelim::default());
    tx.encode_update_v1()
  };

  let u2 = {
    let mut tx = doc.transact_mut();
    let pages = match meta.get(&tx, "pages") {
      Some(yrs::Out::YArray(arr)) => arr,
      _ => panic!("pages not found"),
    };
    pages.push_back(
      &mut tx,
      yrs::MapPrelim::from([
        ("id".to_string(), Any::String("test-page".into())),
        ("title".to_string(), Any::String("Test Page".into())),
        ("createDate".to_string(), Any::from(1775388290315.0)),
        ("updatedDate".to_string(), Any::from(1775388296942.0)),
      ]),
    );
    tx.encode_update_v1()
  };

  // Merge both updates and compute diff from empty state
  let full = merge_updates(vec![u1, u2]).unwrap();
  let empty_sv = vec![0u8];
  let diff = get_missing_diff(&full, &empty_sv).unwrap();

  // Apply diff to a fresh doc — must contain the full state with correct numbers
  let verify = Doc::new();
  let vmeta = verify.get_or_insert_map("meta");
  {
    let mut tx = verify.transact_mut();
    tx.apply_update(Update::decode_v1(&diff).unwrap())
      .expect("apply yjs update");
  }

  let txn = verify.transact();
  let pages = match vmeta.get(&txn, "pages") {
    Some(yrs::Out::YArray(arr)) => arr,
    _ => panic!("pages not found after diff"),
  };
  assert_eq!(pages.len(&txn), 1, "should have 1 page");
  let page = pages.get(&txn, 0).unwrap();
  if let yrs::Out::YMap(m) = page {
    let cd = m.get(&txn, "createDate");
    match cd {
      Some(yrs::Out::Any(Any::Number(n))) => {
        assert_eq!(
          n.as_f64(),
          Some(1775388290315.0),
          "createDate must be preserved exactly through diff, got {n}"
        );
      }
      other => panic!("createDate should be Number, got {:?}", other),
    }
  } else {
    panic!("page entry should be YMap");
  }
}

#[test]
fn test_extract_page_trash_state_dedup_any_trash_wins() {
  // Simulate CRDT duplicate-entry (LRN-20260405-290): two YArray entries for
  // the same page_id, one with trash=true and one without.
  // Expected: extract_page_trash_state returns exactly ONE entry with is_trashed=true.
  use yrs::{Any, Array, Map, Transact};

  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  let mut txn = doc.transact_mut();
  meta.insert(&mut txn, "pages", yrs::ArrayPrelim::default());
  let pages_arr = match meta.get(&txn, "pages") {
    Some(yrs::Out::YArray(arr)) => arr,
    _ => panic!("pages array missing"),
  };
  // Entry 1: trash=true
  pages_arr.push_back(
    &mut txn,
    yrs::MapPrelim::from([
      ("id".to_string(), Any::String("page-abc".into())),
      ("trash".to_string(), Any::Bool(true)),
    ]),
  );
  // Entry 2: same page_id, no trash field
  pages_arr.push_back(
    &mut txn,
    yrs::MapPrelim::from([("id".to_string(), Any::String("page-abc".into()))]),
  );
  // Entry 3: different page, not trashed
  pages_arr.push_back(
    &mut txn,
    yrs::MapPrelim::from([("id".to_string(), Any::String("page-xyz".into()))]),
  );
  drop(txn);
  let data = doc.transact().encode_state_as_update_v1(&yrs::StateVector::default());

  let entries = extract_page_trash_state(&data).expect("extract should succeed");

  // Must return exactly 2 unique pages (page-abc deduplicated, page-xyz normal)
  assert_eq!(
    entries.len(),
    2,
    "expected 2 unique pages, got {}: {:?}",
    entries.len(),
    entries
  );

  let abc = entries.iter().find(|e| e.id == "page-abc").expect("page-abc missing");
  let xyz = entries.iter().find(|e| e.id == "page-xyz").expect("page-xyz missing");

  // any-trash-wins: page-abc had one trash=true entry → must be trashed
  assert!(
    abc.is_trashed,
    "page-abc: any-trash-wins should result in is_trashed=true, got false"
  );
  // page-xyz: no trash entry → not trashed
  assert!(
    !xyz.is_trashed,
    "page-xyz: no trash entry, should be is_trashed=false, got true"
  );
}

// ─────────────────────────────────────────────────────────────────────────
// V6-A-T-09 — flavour_alias_text_extraction
// Invariant: resolve_flavour() normalises both legacy affine:* and canonical
// myoxus:* flavours, so extract_text_from_yjs works on both document formats.
// ─────────────────────────────────────────────────────────────────────────

/// resolve_flavour: canonical myoxus:* flavours pass through unchanged.
#[test]
fn resolve_flavour_canonical_passthrough() {
  assert_eq!(resolve_flavour("myoxus:page"), "myoxus:page");
  assert_eq!(resolve_flavour("myoxus:paragraph"), "myoxus:paragraph");
  assert_eq!(resolve_flavour("myoxus:note"), "myoxus:note");
  assert_eq!(resolve_flavour("myoxus:code"), "myoxus:code");
  assert_eq!(resolve_flavour("myoxus:embed-github"), "myoxus:embed-github");
  assert_eq!(resolve_flavour("myoxus:surface"), "myoxus:surface");
}

/// resolve_flavour: legacy affine:* flavours resolve to canonical myoxus:*.
#[test]
fn resolve_flavour_legacy_aliasing() {
  assert_eq!(resolve_flavour("affine:page"), "myoxus:page");
  assert_eq!(resolve_flavour("affine:paragraph"), "myoxus:paragraph");
  assert_eq!(
    resolve_flavour("affine:heading"),
    "myoxus:paragraph",
    "legacy affine:heading projects to the active paragraph storage flavour"
  );
  assert_eq!(resolve_flavour("affine:note"), "myoxus:note");
  assert_eq!(resolve_flavour("affine:code"), "myoxus:code");
  assert_eq!(resolve_flavour("affine:embed-github"), "myoxus:embed-github");
  assert_eq!(resolve_flavour("affine:surface"), "myoxus:surface");
  assert_eq!(resolve_flavour("affine:list"), "myoxus:list");
  assert_eq!(resolve_flavour("affine:image"), "myoxus:image");
  assert_eq!(resolve_flavour("affine:attachment"), "myoxus:attachment");
  assert_eq!(resolve_flavour("affine:bookmark"), "myoxus:bookmark");
  assert_eq!(resolve_flavour("affine:database"), "myoxus:database");
  assert_eq!(resolve_flavour("affine:latex"), "myoxus:latex");
  assert_eq!(resolve_flavour("affine:frame"), "myoxus:frame");
  assert_eq!(resolve_flavour("affine:embed-linked-doc"), "myoxus:embed-linked-doc");
  assert_eq!(resolve_flavour("affine:embed-synced-doc"), "myoxus:embed-synced-doc");
}

/// resolve_flavour: unknown / custom flavours pass through unchanged.
#[test]
fn resolve_flavour_unknown_passthrough() {
  assert_eq!(resolve_flavour("custom:block"), "custom:block");
  assert_eq!(resolve_flavour(""), "");
  assert_eq!(resolve_flavour("affine:unknown-block"), "affine:unknown-block");
}

#[test]
fn workspace_collection_decoder_preserves_rules_and_rejects_duplicate_ids() {
  let encode = |collections: serde_json::Value| {
    let doc = Doc::new();
    let setting = doc.get_or_insert_map("setting");
    let mut txn = doc.transact_mut();
    setting.insert(&mut txn, "collections", json_to_yjs_any(&collections).unwrap());
    txn.encode_update_v1()
  };
  let update = encode(serde_json::json!([{
    "id": "delivery",
    "name": "Delivery",
    "rules": {"filters": [{"type": "system", "key": "status"}]},
    "allowList": ["doc-a"],
    "futureRule": {"preserved": true}
  }]));
  let collections = extract_workspace_collections(&update).unwrap();
  assert_eq!(collections.len(), 1);
  assert_eq!(
    collections[0].pointer("/futureRule/preserved"),
    Some(&serde_json::Value::Bool(true))
  );

  let duplicate = encode(serde_json::json!([
    {"id": "delivery", "name": "A"},
    {"id": "delivery", "name": "B"}
  ]));
  assert!(
    extract_workspace_collections(&duplicate)
      .unwrap_err()
      .contains("not unique")
  );
}

#[test]
fn prepend_blocks_to_snapshot_prepends_live_event_block_with_workspace_id() {
  let snapshot = markdown_to_yjs("Protocol for Sync 2026-12-29", "## Agenda\n\n- Topic A").expect("base snapshot");
  assert!(!snapshot_has_event_block(&snapshot, None).expect("no event block initially"));

  let ws_id = Uuid::new_v4().to_string();
  let evt_id = Uuid::new_v4().to_string();
  let prepended = prepend_blocks_to_snapshot(
    &snapshot,
    &[DocumentFragmentBlock::Event {
      event_id: evt_id.clone(),
      workspace_id: Some(ws_id.clone()),
    }],
  )
  .expect("prepend event block");

  assert!(snapshot_has_event_block(&prepended, None).expect("has event block"));
  assert!(snapshot_has_event_block(&prepended, Some(&evt_id)).expect("matches event_id"));
  assert!(!snapshot_has_event_block(&prepended, Some("other-event")).expect("different event_id"));

  let doc = Doc::new();
  doc
    .transact_mut()
    .apply_update(Update::decode_v1(&prepended).expect("decode"))
    .expect("apply");
  let blocks = doc.get_or_insert_map("blocks");
  let txn = doc.transact();
  let note = blocks
    .iter(&txn)
    .find_map(|(_, v)| match v {
      yrs::Out::YMap(m) if block_string(&m, &txn, "flavour").as_deref() == Some("myoxus:note") => Some(m),
      _ => None,
    })
    .expect("note root");
  let yrs::Out::YArray(children) = note.get(&txn, "sys:children").expect("children") else {
    panic!("children array");
  };
  let first_id = children.get(&txn, 0).expect("first child").to_string(&txn);
  let yrs::Out::YMap(first) = blocks.get(&txn, first_id.as_str()).expect("first block") else {
    panic!("first block map");
  };
  assert_eq!(block_string(&first, &txn, "flavour").as_deref(), Some("myoxus:event"));
  assert_eq!(
    block_string(&first, &txn, "prop:eventId").as_deref(),
    Some(evt_id.as_str())
  );
  assert_eq!(
    block_string(&first, &txn, "prop:workspaceId").as_deref(),
    Some(ws_id.as_str())
  );

  // Untrusted JSON deserialization must ignore `workspaceId` (server-internal only).
  let decoded: DocumentFragmentBlock = serde_json::from_value(serde_json::json!({
    "kind": "event",
    "eventId": evt_id,
    "workspaceId": "forged-workspace"
  }))
  .expect("deserialize event block");
  assert!(matches!(
    decoded,
    DocumentFragmentBlock::Event { workspace_id: None, .. }
  ));

  // Unprefixed `eventId` in a second `myoxus:note` is also detected.
  let multi = Doc::new();
  {
    let blocks = multi.get_or_insert_map("blocks");
    let mut txn = multi.transact_mut();
    let page = blocks.insert(&mut txn, "page", yrs::MapPrelim::default());
    page.insert(&mut txn, "sys:flavour", "myoxus:page");
    let page_children = page.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    page_children.push_back(&mut txn, "note1");
    page_children.push_back(&mut txn, "note2");
    let note1 = blocks.insert(&mut txn, "note1", yrs::MapPrelim::default());
    note1.insert(&mut txn, "sys:flavour", "myoxus:note");
    note1.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    let note2 = blocks.insert(&mut txn, "note2", yrs::MapPrelim::default());
    note2.insert(&mut txn, "sys:flavour", "myoxus:note");
    let note2_children = note2.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    note2_children.push_back(&mut txn, "evt2");
    let evt = blocks.insert(&mut txn, "evt2", yrs::MapPrelim::default());
    evt.insert(&mut txn, "sys:flavour", "myoxus:event");
    evt.insert(&mut txn, "eventId", "unprefixed-evt");
  }
  let multi_bytes = multi.transact().encode_state_as_update_v1(&yrs::StateVector::default());
  assert!(snapshot_has_event_block(&multi_bytes, Some("unprefixed-evt")).expect("second note event"));
}

#[test]
fn empty_json_array_for_meeting_participants_works_as_scalar_and_repeat_and_enforces_bounds() {
  let snapshot = markdown_to_yjs("Sync", "Attendees: {{meeting.participants}}").expect("snapshot");
  let vars = HashMap::from([(
    "meeting.participants".to_string(),
    NativeTemplateVariable::StringList(vec![]),
  )]);
  let rendered = instantiate_native_template(&snapshot, &vars).expect("empty json array as scalar");
  assert!(
    extract_text_from_yjs(&rendered.snapshot)
      .expect("extract")
      .markdown
      .contains("Attendees:")
  );
  assert!(rendered.unresolved_variables.is_empty());

  // Empty JSON array (`StringList(vec![])`) also triggers optional empty-prototype repeat mode.
  let repeat_doc = Doc::new();
  {
    let blocks = repeat_doc.get_or_insert_map("blocks");
    let mut txn = repeat_doc.transact_mut();
    let page = blocks.insert(&mut txn, "page", yrs::MapPrelim::default());
    page.insert(&mut txn, "sys:flavour", "myoxus:page");
    let page_children = page.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    page_children.push_back(&mut txn, "note");
    let note = blocks.insert(&mut txn, "note", yrs::MapPrelim::default());
    note.insert(&mut txn, "sys:flavour", "myoxus:note");
    let note_children = note.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    note_children.push_back(&mut txn, "item");
    let item = blocks.insert(&mut txn, "item", yrs::MapPrelim::default());
    item.insert(&mut txn, "sys:flavour", "myoxus:list");
    item.insert(&mut txn, "prop:type", "bulleted");
    item.insert(&mut txn, "prop:text", yrs::TextPrelim::new("{{participant.name}}"));
    item.insert(
      &mut txn,
      "prop:repeat",
      Any::Map(Arc::new(HashMap::from([
        ("source".to_string(), Any::String("meeting.participants".into())),
        ("alias".to_string(), Any::String("participant".into())),
      ]))),
    );
  }
  let repeat_snapshot = repeat_doc
    .transact()
    .encode_state_as_update_v1(&yrs::StateVector::default());
  let repeat_rendered = instantiate_native_template(&repeat_snapshot, &vars).expect("empty json array as repeat");
  assert!(repeat_rendered.unresolved_variables.is_empty());

  // Scalar Records must still enforce record-entry limits (>500 records rejected).
  let oversized = HashMap::from([(
    "meeting.participants".to_string(),
    NativeTemplateVariable::Records(
      (0..501)
        .map(|i| HashMap::from([("name".to_string(), format!("User {i}"))]))
        .collect(),
    ),
  )]);
  assert!(instantiate_native_template(&snapshot, &oversized).is_err());
}

#[test]
fn optional_template_variable_registry_includes_project_preparation_and_meeting() {
  for required in [
    "project.title",
    "preparation.notes",
    "meeting.title",
    "meeting.date",
    "meeting.date_long",
    "meeting.weekday",
    "meeting.start_time",
    "meeting.end_time",
    "meeting.time_range",
    "meeting.duration",
    "meeting.location",
    "meeting.organizer.name",
    "meeting.organizer.email",
    "meeting.participants",
    "meeting.notes",
  ] {
    assert!(
      is_optional_template_variable(required),
      "missing optional var {required}"
    );
  }
  assert!(!is_optional_template_variable("meeting.unknown"));
}
