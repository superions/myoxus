// SPDX-License-Identifier: AGPL-3.0-or-later

//! Excel indexes the file tables independently. Append only new records,
//! never reorder or replace a font or xf shared by untouched cells.
use super::{EditError, InvalidPackage, LimitExceeded, Result, prefix, xml_options};
use craft_xml::{El, Event, Local};
use std::collections::HashMap;

pub(super) struct Group<'a> {
  records: Vec<&'a El>,
  ids: HashMap<String, usize>,
  pub added: String,
  pub count: usize,
  limit: usize,
}
impl<'a> Group<'a> {
  pub fn new(root: &'a El, group: &str, name: &'static str, limit: usize) -> Self {
    let records: Vec<_> = root
      .child(Local(group))
      .into_iter()
      .flat_map(|v| v.children(Local(name)))
      .collect();
    let ids = records.iter().enumerate().map(|(i, e)| (e.to_xml(), i)).collect();
    Self {
      count: records.len(),
      records,
      ids,
      added: String::new(),
      limit,
    }
  }
  pub fn base(&self, id: u32) -> Result<&'a El> {
    self.records.get(id as usize).copied().ok_or(InvalidPackage.into())
  }
  pub fn index(&mut self, entry: &El) -> Result<usize> {
    let xml = entry.to_xml();
    if let Some(&id) = self.ids.get(&xml) {
      return Ok(id);
    }
    if self.count >= self.limit || (self.added.len() + xml.len()) as u64 > gridcraft_xlsx::MAX_PART {
      return Err(LimitExceeded.into());
    }
    let id = self.count;
    self.added.push_str(&xml);
    self.ids.insert(xml, id);
    self.count += 1;
    Ok(id)
  }
}

/// Retain the original bytes of all prior entries, including namespace
/// declarations and opaque extensions inside and outside the collection.
pub(super) fn append(bytes: &mut Vec<u8>, group: &str, count: usize, added: &str) -> Result<()> {
  if added.is_empty() {
    return Ok(());
  }
  if (bytes.len() + added.len()) as u64 > gridcraft_xlsx::MAX_PART {
    return Err(LimitExceeded.into());
  }
  let mut ev = xml_options().events(bytes);
  let mut depth = 0;
  let mut root = None;
  let mut start = None;
  let mut dxf_insert: Option<usize> = None;
  while let Some(event) = ev.next().map_err(|_| InvalidPackage)? {
    match event {
      Event::Start { name, attrs } => {
        depth += 1;
        if depth == 1 {
          root = Some((ev.span().end, name));
        } else if depth == 2 {
          let local = name.rsplit(':').next().unwrap_or(name.as_str());
          if local == group {
            start = Some((
              ev.span(),
              El {
                name,
                attrs,
                ..Default::default()
              },
            ));
          } else if group == "dxfs" && dxf_insert.is_none() && matches!(local, "tableStyles" | "colors" | "extLst") {
            dxf_insert = Some(ev.span().start);
          }
        }
      }
      Event::End { .. } => {
        if depth == 1 && group == "dxfs" && dxf_insert.is_none() {
          dxf_insert = Some(ev.span().start);
        }
        if depth == 2
          && let Some((span, mut header)) = start.take()
        {
          header.set_attr("count", count);
          let mut open = super::super::opening(&header)?;
          let close = ev.span();
          if span == close {
            open.extend_from_slice(added.as_bytes());
            open.extend(format!("</{}>", header.name).bytes());
          } else {
            bytes.splice(close.start..close.start, added.bytes());
          }
          bytes.splice(span, open);
          return Ok(());
        }
        depth -= 1;
      }
      _ => (),
    }
  }
  let (at, name) = root.ok_or(InvalidPackage)?;
  if group == "numFmts" {
    let tag = format!("{}numFmts", prefix(&name));
    bytes.splice(at..at, format!("<{tag} count=\"{count}\">{added}</{tag}>").bytes());
    return Ok(());
  }
  if group == "dxfs" {
    let insert_at = dxf_insert.ok_or(InvalidPackage)?;
    let tag = format!("{}dxfs", prefix(&name));
    bytes.splice(
      insert_at..insert_at,
      format!("<{tag} count=\"{count}\">{added}</{tag}>").bytes(),
    );
    return Ok(());
  }
  Err(EditError::Package(InvalidPackage))
}
