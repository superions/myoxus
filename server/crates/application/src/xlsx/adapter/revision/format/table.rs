// SPDX-License-Identifier: AGPL-3.0-or-later

//! Excel indexes the file tables independently. Append only new records,
//! never reorder or replace a font or xf shared by untouched cells.
use super::{EditError, InvalidPackage, LimitExceeded, Result, prefix, xml_options};
use craft_xml::{El, Event, Local};
use std::collections::{HashMap, HashSet};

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

/// Explicit currencies need stable symbols even across Excel locales.
pub(super) fn number(root: &El, code: &str) -> Result<(u32, Option<El>)> {
  let mut used = HashSet::new();
  for el in root.descendants() {
    if let Some(id) = el.attr_u32("numFmtId") {
      used.insert(id);
    }
  }
  let formats = root.child(Local("numFmts")).unwrap_or(root);
  for n in formats.children(Local("numFmt")) {
    if n.attr("formatCode") == Some(code) {
      return Ok((n.attr_u32("numFmtId").ok_or(InvalidPackage)?, None));
    }
  }
  // Excel has a small workbook-wide custom format limit.
  if formats.children(Local("numFmt")).count() >= 250 {
    return Err(LimitExceeded.into());
  }
  let id = (164..=65535).find(|n| !used.contains(n)).ok_or(LimitExceeded)?;
  let tag = El::new(format!("{}numFmt", prefix(&formats.name)))
    .with_attr("numFmtId", id)
    .with_attr("formatCode", code);
  Ok((id, Some(tag)))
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
  while let Some(event) = ev.next().map_err(|_| InvalidPackage)? {
    match event {
      Event::Start { name, attrs } => {
        depth += 1;
        if depth == 1 {
          root = Some((ev.span().end, name));
        } else if depth == 2 && name.rsplit(':').next() == Some(group) {
          start = Some((
            ev.span(),
            El {
              name,
              attrs,
              ..Default::default()
            },
          ));
        }
      }
      Event::End { .. } => {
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
  if group != "numFmts" {
    return Err(EditError::Package(InvalidPackage));
  }
  let (at, name) = root.ok_or(InvalidPackage)?;
  let tag = format!("{}numFmts", prefix(&name));
  bytes.splice(at..at, format!("<{tag} count=\"{count}\">{added}</{tag}>").bytes());
  Ok(())
}
