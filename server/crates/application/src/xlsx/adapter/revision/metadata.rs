// SPDX-License-Identifier: AGPL-3.0-or-later

//! A cell's cm value selects a one-based record, not a feature flag. Never
//! overwrite existing rich-value or third-party metadata with a default table.
use super::{EditError, HashMap, InvalidPackage, Revision, part, sheet::prefix, xml_options};
use craft_xml::{El, Event, Local};

pub(super) const PATH: &str = "xl/metadata.xml";
const RELS: &str = "xl/_rels/workbook.xml.rels";
const TYPES: &str = "[Content_Types].xml";

pub(super) struct Metadata {
  pub dynamic: Option<u32>,
}
impl Metadata {
  pub fn load(revision: &Revision<'_>, archive: &mut craft_zip::Archive<'_>) -> Result<Self, EditError> {
    let Some(path) = &revision.opened.inspection.metadata else {
      return Ok(Self { dynamic: None });
    };
    let root = xml_options().parse(&part(archive, path)?).map_err(|_| InvalidPackage)?;
    let types = root.child(Local("metadataTypes"));
    let kind = types
      .and_then(|t| {
        t.children(Local("metadataType"))
          .position(|e| e.attr("name") == Some("XLDAPR"))
      })
      .map(|i| i as u32 + 1);
    let future = root
      .children(Local("futureMetadata"))
      .find(|e| e.attr("name") == Some("XLDAPR"));
    let record = future
      .and_then(|f| {
        f.children(Local("bk")).position(|e| {
          e.descendants()
            .any(|e| e.local() == "dynamicArrayProperties" && e.attr_bool("fDynamic") == Some(true))
        })
      })
      .map(|i| i as u32);
    let dynamic = kind.zip(record).and_then(|(kind, record)| {
      let table = root.child(Local("cellMetadata"))?;
      let index = table.children(Local("bk")).position(|e| {
        let mut entries = e.elements();
        let Some(rc) = entries.next() else { return false };
        rc.local() == "rc"
          && rc.attr_u32("t") == Some(kind)
          && rc.attr_u32("v") == Some(record)
          && entries.next().is_none()
      })?;
      Some(index as u32 + 1)
    });
    Ok(Self { dynamic })
  }

  pub fn ensure_dynamic(
    &mut self,
    revision: &Revision<'_>,
    archive: &mut craft_zip::Archive<'_>,
    changes: &mut HashMap<String, Vec<u8>>,
  ) -> Result<u32, EditError> {
    if let Some(id) = self.dynamic {
      return Ok(id);
    }
    if revision.opened.inspection.metadata.is_some() || revision.parts.contains_key(PATH) {
      return Err(InvalidPackage.into());
    }
    let mut rels = part(archive, RELS)?;
    let id = "rIdMyoxusMetadata";
    let tree = xml_options().parse(&rels).map_err(|_| InvalidPackage)?;
    if tree.elements().any(|el| el.attr("Id") == Some(id)) {
      return Err(InvalidPackage.into());
    }
    let ns = if tree.elements().any(|el| {
      el.attr("Type")
        .is_some_and(|ty| ty == "http://purl.oclc.org/ooxml/officeDocument/relationships/worksheet")
    }) {
      "http://purl.oclc.org/ooxml/officeDocument/relationships"
    } else {
      "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    };
    append(
      &mut rels,
      El::new("Relationship")
        .with_attr("Id", id)
        .with_attr("Type", format!("{ns}/sheetMetadata"))
        .with_attr("Target", "metadata.xml"),
    )?;
    let mut types = part(archive, TYPES)?;
    append(
      &mut types,
      El::new("Override").with_attr("PartName", format!("/{PATH}")).with_attr(
        "ContentType",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml",
      ),
    )?;
    changes.insert(RELS.into(), rels);
    changes.insert(TYPES.into(), types);
    changes.insert(PATH.into(), gridcraft_xlsx::DYNAMIC_METADATA.as_bytes().to_vec());
    self.dynamic = Some(1);
    Ok(1)
  }
}

fn append(bytes: &mut Vec<u8>, mut tag: El) -> Result<(), EditError> {
  let mut events = xml_options().events(bytes);
  let mut depth = 0;
  while let Some(event) = events.next().map_err(|_| InvalidPackage)? {
    match event {
      Event::Start { .. } => depth += 1,
      Event::End { name } => {
        depth -= 1;
        if depth == 0 {
          tag.name = format!("{}{}", prefix(&name), tag.name);
          let offset = events.span().start;
          bytes.splice(offset..offset, tag.to_xml().bytes());
          return Ok(());
        }
      }
      _ => (),
    }
  }
  Err(InvalidPackage.into())
}

/// A calculation chain is an optional execution order, never a dependency
/// graph. Delete only its own references, including in an already amended
/// relationships part if this edit also introduced array metadata.
pub(super) fn remove_chain(
  archive: &mut craft_zip::Archive<'_>,
  changes: &mut HashMap<String, Vec<u8>>,
  id: &str,
  path: &str,
) -> Result<(), EditError> {
  let path = format!("/{path}");
  for (name, tag, key, value) in [
    (RELS, "Relationship", "Id", id),
    (TYPES, "Override", "PartName", path.as_str()),
  ] {
    let mut bytes = match changes.remove(name) {
      Some(bytes) => bytes,
      None => part(archive, name)?,
    };
    let mut events = xml_options().events(&bytes);
    let mut start = None;
    let mut depth = 0;
    let mut found = None;
    while let Some(event) = events.next().map_err(|_| InvalidPackage)? {
      match event {
        Event::Start { name, attrs } => {
          depth += 1;
          if depth == 2 && name.rsplit(':').next() == Some(tag) && attrs.iter().any(|(k, v)| k == key && v == value) {
            start = Some(events.span().start);
          }
        }
        Event::End { .. } => {
          if depth == 2
            && let Some(at) = start.take()
          {
            found = Some(at..events.span().end);
            break;
          }
          depth -= 1;
        }
        _ => (),
      }
    }
    if let Some(range) = found {
      bytes.drain(range);
    } else if name == RELS {
      return Err(InvalidPackage.into());
    }
    changes.insert(name.into(), bytes);
  }
  Ok(())
}

/// Derive a calendar format from Normal without renumbering existing xfs.
/// Model style IDs are interned and cannot be used as package indices.
pub(super) fn date_xf(
  archive: &mut craft_zip::Archive<'_>,
  changes: &mut HashMap<String, Vec<u8>>,
  path: &str,
) -> Result<usize, EditError> {
  let mut bytes = part(archive, path)?;
  let mut events = xml_options().events(&bytes);
  let mut depth = 0;
  let mut group = None;
  let mut close = None;
  while let Some(event) = events.next().map_err(|_| InvalidPackage)? {
    match event {
      Event::Start { name, attrs } => {
        depth += 1;
        if depth == 2 && name.rsplit(':').next() == Some("cellXfs") {
          group = Some((
            events.span(),
            El {
              name,
              attrs,
              ..Default::default()
            },
          ));
        }
      }
      Event::End { .. } => {
        if depth == 2 && group.is_some() {
          close = Some(events.span().start);
          break;
        }
        depth -= 1;
      }
      _ => (),
    }
  }
  let (start, mut header) = group.ok_or(InvalidPackage)?;
  let end = close.ok_or(InvalidPackage)?;
  let root = xml_options().parse(&bytes).map_err(|_| InvalidPackage)?;
  let xfs = root.child(Local("cellXfs")).ok_or(InvalidPackage)?;
  let mut format = xfs.child(Local("xf")).ok_or(InvalidPackage)?.clone();
  format.set_attr("numFmtId", 14);
  format.set_attr("applyNumberFormat", 1);
  if let Some(id) = xfs.children(Local("xf")).position(|e| *e == format) {
    return Ok(id);
  }
  let count = xfs.children(Local("xf")).count();
  if count >= 65490 {
    return Err(super::LimitExceeded.into());
  }
  header.set_attr("count", count + 1);

  bytes.splice(end..end, format.to_xml().bytes());
  bytes.splice(start, super::opening(&header)?);
  changes.insert(path.to_owned(), bytes);
  Ok(count)
}
