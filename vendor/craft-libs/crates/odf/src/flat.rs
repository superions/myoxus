//! Flat OpenDocument files (`.fodt`, `.fods`, `.fodp`, `.fodg`; ODF 1.3 Part 3 §2.1.2 and
//! §3.1.2): the whole document in one `office:document` element, its pictures inline
//! (`office:binary-data`, base64) and its embedded objects inline (`math:math` or another
//! `office:document` inside `draw:object`). [`to_package`] takes one apart into a package's
//! files; [`from_package`] puts a package's files together. Neither looks at what the document
//! says.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::{Error, Limits, Package, PackageWriter};

/// Deepest nesting of one element name followed (deeper is malformed).
const MAX_XML_DEPTH: usize = 512;

/// The top-level parts of a flat document, in the order a package's files take them.
const META: &str = "office:meta";
const SETTINGS: &str = "office:settings";
const FONTS: &str = "office:font-face-decls";
const STYLES: &str = "office:styles";
const AUTOMATIC: &str = "office:automatic-styles";
const MASTERS: &str = "office:master-styles";
const BODY: &str = "office:body";

/// Most pictures and formulas taken out of a flat document (hostile files).
const MAX_INLINE: usize = 10_000;

/// Byte offset of the first unquoted `>` at or after `from`, or `None` if unclosed.
fn find_tag_end(xml: &str, from: usize) -> Option<usize> {
    let bytes = xml.as_bytes();
    let mut i = from;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// If `xml[pos..]` starts with an XML comment, CDATA section, or processing instruction, return
/// the byte offset immediately after it (or `xml.len()` if unterminated).
fn skip_xml_special(xml: &str, pos: usize) -> Option<usize> {
    let rest = xml.get(pos..)?;
    if rest.starts_with("<!--") {
        Some(rest.get(4..).and_then(|r| r.find("-->")).map_or(xml.len(), |e| pos + 4 + e + 3))
    } else if rest.starts_with("<![CDATA[") {
        Some(rest.get(9..).and_then(|r| r.find("]]>")).map_or(xml.len(), |e| pos + 9 + e + 3))
    } else if rest.starts_with("<?") {
        Some(rest.get(2..).and_then(|r| r.find("?>")).map_or(xml.len(), |e| pos + 2 + e + 2))
    } else {
        None
    }
}

/// Find the next opening tag `<name...>` at or after `from`, skipping XML comments, CDATA, and
/// processing instructions in strictly linear time. Returns `(start, tag_end, self_closed)`.
fn find_next_open_tag(xml: &str, mut from: usize, open: &str) -> Option<(usize, usize, bool)> {
    while let Some(rel) = xml.get(from..).and_then(|r| r.find('<')) {
        let pos = from + rel;
        if let Some(after_special) = skip_xml_special(xml, pos) {
            from = after_special;
            continue;
        }
        let rest = xml.get(pos..).unwrap_or("");
        if let Some(after_name) = rest.strip_prefix(open)
            && after_name.chars().next().is_some_and(|c| c == '>' || c == '/' || c.is_whitespace())
        {
            // No unquoted `>` anywhere ahead means the tag (and any further tag) is unterminated.
            let tag_end = find_tag_end(xml, pos + open.len())?;
            let self_closed = xml.as_bytes().get(tag_end.saturating_sub(1)) == Some(&b'/');
            return Some((pos, tag_end, self_closed));
        }
        from = pos + 1;
    }
    None
}

/// Quote- and whitespace-aware lookup of attribute `target` inside an opening tag's attribute
/// slice `attrs`. Returns `(span_start, span_end, raw_value)` where `span_start..span_end`
/// includes any leading whitespace before the attribute name.
fn find_xml_attr_span<'a>(attrs: &'a str, target: &str) -> Option<(usize, usize, &'a str)> {
    let bytes = attrs.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let ws_start = i;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'=' | b'/' | b'>') {
            i += 1;
        }
        if i == name_start {
            break;
        }
        let name = attrs.get(name_start..i)?;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            break;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let &quote = bytes.get(i).filter(|b| matches!(**b, b'"' | b'\''))?;
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let val = attrs.get(val_start..i)?;
        i += 1;
        if name == target {
            return Some((ws_start, i, val));
        }
    }
    None
}

/// Element `name` in `xml` (its first one, start to end, or self-closed); "" when there is none.
fn element<'a>(xml: &'a str, name: &str) -> &'a str {
    let open = format!("<{name}");
    let Some((start, tag_end, self_closed)) = find_next_open_tag(xml, 0, &open) else {
        return "";
    };
    if self_closed {
        return xml.get(start..=tag_end).unwrap_or("");
    }
    // Its end: the close tag at its own depth (a chart object inside holds an `office:body`,
    // an `office:document` of its own). Single monotonic forward scan over `<` tokens avoids
    // quadratic re-scanning on repeated unclosed tags.
    let close_prefix = format!("</{name}");
    let mut depth = 0usize;
    let mut at = tag_end + 1;
    while let Some(rel) = xml.get(at..).and_then(|r| r.find('<')) {
        let pos = at + rel;
        if let Some(after_special) = skip_xml_special(xml, pos) {
            at = after_special;
            continue;
        }
        let rest = xml.get(pos..).unwrap_or("");
        if let Some(after_close) = rest.strip_prefix(&close_prefix)
            && let Some(trimmed) = after_close.trim_start().strip_prefix('>')
        {
            let close_end = xml.len() - trimmed.len();
            if depth == 0 {
                return xml.get(start..close_end).unwrap_or("");
            }
            depth -= 1;
            at = close_end;
            continue;
        }
        if let Some(after_open) = rest.strip_prefix(&open)
            && after_open.chars().next().is_some_and(|c| c == '>' || c == '/' || c.is_whitespace())
        {
            let Some(gt) = find_tag_end(xml, pos + open.len()) else {
                // Unclosed (malformed): to the end.
                return xml.get(start..).unwrap_or("");
            };
            let is_self_closed = xml.as_bytes().get(gt.saturating_sub(1)) == Some(&b'/');
            if !is_self_closed {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return xml.get(start..).unwrap_or("");
                }
            }
            at = gt + 1;
            continue;
        }
        at = pos + 1;
    }
    // Unclosed (malformed): to the end.
    xml.get(start..).unwrap_or("")
}

/// What is inside element `el` (an element string as [`element`] gives).
fn inner(el: &str) -> &str {
    let Some(tag_end) = find_tag_end(el, 0) else { return "" };
    if el.get(..tag_end).is_some_and(|t| t.ends_with('/')) {
        return "";
    }
    let end = el.rfind("</").unwrap_or(el.len());
    el.get(tag_end + 1..end.max(tag_end + 1)).unwrap_or("")
}

/// The extension of picture `data`, by its first bytes.
fn picture_ext(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG") {
        "png"
    } else if data.starts_with(b"\xff\xd8") {
        "jpg"
    } else if data.starts_with(b"GIF8") {
        "gif"
    } else if data.starts_with(b"<svg") || data.starts_with(b"<?xml") {
        "svg"
    } else {
        "bin"
    }
}

/// Where the first `draw:object` holding its object inline (no `xlink:href`, not self-closed)
/// starts in `xml`.
fn inline_object(xml: &str) -> Option<usize> {
    let mut from = 0;
    while let Some((pos, tag_end, self_closed)) = find_next_open_tag(xml, from, "<draw:object") {
        let attrs = xml.get(pos + "<draw:object".len()..tag_end).unwrap_or("").trim_end_matches('/');
        if !self_closed && find_xml_attr_span(attrs, "xlink:href").is_none() {
            return Some(pos);
        }
        from = tag_end + 1;
    }
    None
}

const PICTURE: &str = "<office:binary-data>";

#[cfg(test)]
thread_local! {
    /// Bytes the searches for inline pictures and objects looked through on this thread (tests:
    /// the work is linear in the document, #2219).
    pub(crate) static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Notes that a search looked through `xml[from..to]` (counted in tests only).
fn scanned(from: usize, to: usize) {
    #[cfg(test)]
    SCANNED.with(|s| s.set(s.get().saturating_add(to.saturating_sub(from))));
    #[cfg(not(test))]
    let _ = (from, to);
}

/// Find the next occurrence of closing tag `close` (e.g. `</office:binary-data>`) at or after
/// `from`, skipping XML comments, CDATA sections, and processing instructions in linear time.
fn find_close_tag(xml: &str, mut from: usize, close: &str) -> Option<usize> {
    while let Some(rel) = xml.get(from..).and_then(|r| r.find('<')) {
        let pos = from + rel;
        if let Some(after_special) = skip_xml_special(xml, pos) {
            from = after_special;
            continue;
        }
        if xml.get(pos..).is_some_and(|r| r.starts_with(close)) {
            return Some(pos);
        }
        from = pos + 1;
    }
    None
}

/// Where the next inline picture's data (`<office:binary-data>`) starts at or after `from`,
/// skipping XML comments, CDATA sections, and processing instructions.
fn next_picture(xml: &str, from: usize) -> Option<usize> {
    let mut cursor = from;
    let mut found = None;
    while let Some((pos, tag_end, self_closed)) = find_next_open_tag(xml, cursor, "<office:binary-data") {
        if !self_closed {
            found = Some(pos);
            break;
        }
        cursor = tag_end + 1;
    }
    scanned(from, found.map_or(xml.len(), |i| i + PICTURE.len()));
    found
}

/// Where the next inline object ([`inline_object`]) starts at or after `from`.
fn next_object(xml: &str, from: usize) -> Option<usize> {
    let found = xml.get(from..).and_then(inline_object).map(|i| from + i);
    scanned(from, found.map_or(xml.len(), |i| i + "<draw:object".len()));
    found
}

/// `xml` with its inline pictures and formulas moved into `files` (named as a package names
/// them) and pointed at there, as a package's content holds them.
fn take_out(xml: &str, files: &mut Vec<(String, Vec<u8>)>, folders: &mut Vec<(String, String)>, max_entry: u64) -> String {
    let mut out = String::with_capacity(xml.len());
    // How far `xml` has been copied or taken out.
    let mut pos = 0;
    // The next picture and the next inline object, each searched for again only once `pos` has
    // passed it: searching the whole rest for both on every pass made a document with many of
    // one and none of the other quadratic (#2219).
    let (mut pic, mut obj) = (next_picture(xml, 0), next_object(xml, 0));
    loop {
        if pic.is_some_and(|p| p < pos) {
            pic = next_picture(xml, pos);
        }
        if obj.is_some_and(|o| o < pos) {
            obj = next_object(xml, pos);
        }
        let (at, picture) = match (pic, obj) {
            (Some(p), Some(o)) if o < p => (o, false),
            (Some(p), _) => (p, true),
            (None, Some(o)) => (o, false),
            (None, None) => break,
        };
        let (Some(before), Some(from)) = (xml.get(pos..at), xml.get(at..)) else { break };
        let close = if picture { "</office:binary-data>" } else { "</draw:object>" };
        let open_len = find_tag_end(from, 0).map_or(0, |e| e + 1);
        let Some(end) = find_close_tag(from, open_len, close) else {
            out.push_str(before);
            pos = at;
            break;
        };
        let body = from.get(open_len..end).unwrap_or("");
        let after = (at + end + close.len()).min(xml.len());
        let n = files.len() + 1;
        if files.len() >= MAX_INLINE {
            out.push_str(before);
            pos = after;
            continue;
        }
        if picture {
            // The picture's `draw:image` start tag (just before) gets the package's reference.
            let b64: String = body.chars().filter(|c| !c.is_whitespace()).collect();
            let data = STANDARD.decode(b64.as_bytes()).ok().filter(|d| d.len() as u64 <= max_entry).unwrap_or_default();
            // The element holding the data: the start tag just before it.
            let holder = before.rfind('<').filter(|_| !data.is_empty()).and_then(|i| {
                let tag = before.get(i..).unwrap_or("");
                ["<draw:image", "<draw:object-ole"]
                    .into_iter()
                    .find(|el| tag.starts_with(el) && tag.get(el.len()..).is_some_and(|r| r.starts_with([' ', '>', '\n', '\t', '\r'])))
                    .map(|el| (i, el))
            });
            match holder {
                Some((at, el)) => {
                    let name = if el == "<draw:image" { format!("Pictures/flat{n}.{}", picture_ext(&data)) } else { format!("Object flat{n}") };
                    let (head, tag) = before.split_at(at);
                    out.push_str(head);
                    out.push_str(&format!("{el} xlink:href=\"{}\"", if el == "<draw:image" { name.clone() } else { format!("./{name}") }));
                    out.push_str(tag.get(el.len()..).unwrap_or(""));
                    files.push((name, data));
                }
                None => out.push_str(before),
            }
        } else {
            let dir = format!("Object flat{n}");
            out.push_str(before);
            out.push_str(&format!("<draw:object xlink:href=\"./{dir}\"/>"));
            // A sub-document (a chart, a spreadsheet) goes back into its files; a formula is
            // its `content.xml`.
            match package_parts(body.trim()) {
                Some(parts) => {
                    if let Some(mime) = mimetype_of(body.trim()) {
                        folders.push((format!("{dir}/"), mime));
                    }
                    for (name, xml) in ["content.xml", "styles.xml", "meta.xml", "settings.xml"].into_iter().zip(parts) {
                        files.push((format!("{dir}/{name}"), xml.into_bytes()));
                    }
                }
                None => files.push((format!("{dir}/content.xml"), body.as_bytes().to_vec())),
            }
        }
        pos = after;
    }
    out.push_str(xml.get(pos..).unwrap_or(""));
    out
}

/// A flat document taken apart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlatDocument {
    /// The root's `office:mimetype`.
    pub mimetype: Option<String>,
    /// `content.xml`: fonts, automatic styles and the body.
    pub content: String,
    /// `styles.xml`: fonts, styles, automatic styles and master styles.
    pub styles: String,
    /// `meta.xml`.
    pub meta: String,
    /// `settings.xml`.
    pub settings: String,
    /// The pictures and embedded objects that were inline, named as a package names them
    /// (`Pictures/flat1.png`, `Object flat2/content.xml`); `content` and `styles` point at them.
    pub files: Vec<(String, Vec<u8>)>,
    /// The folders of embedded sub-documents and their media types (`Object flat2/`).
    pub folders: Vec<(String, String)>,
}

/// Takes a flat document apart. At most 10,000 pictures and objects are taken out (the rest
/// are dropped), and a picture larger than [`Limits::max_entry`] is left out.
pub fn split(bytes: &[u8], limits: &Limits) -> Result<FlatDocument, Error> {
    let xml = std::str::from_utf8(bytes).map_err(|_| Error::Flat("not UTF-8 text"))?;
    let root = element(xml, "office:document");
    let [content, styles, meta, settings] = package_parts(root).ok_or(Error::Flat("no office:document"))?;
    let (mut files, mut folders) = (Vec::new(), Vec::new());
    let content = take_out(&content, &mut files, &mut folders, limits.max_entry);
    let styles = take_out(&styles, &mut files, &mut folders, limits.max_entry);
    Ok(FlatDocument { mimetype: mimetype_of(root), content, styles, meta, settings, files, folders })
}

/// A flat document as a package, of the media type its root declares, else `default_mime`.
/// The files are stored, not deflated: the package is for a reader to open, not to keep.
pub fn to_package(bytes: &[u8], default_mime: &str, limits: &Limits) -> Result<Vec<u8>, Error> {
    let doc = split(bytes, limits)?;
    let mut w = PackageWriter::new(doc.mimetype.as_deref().unwrap_or(default_mime));
    for (name, xml) in [("content.xml", &doc.content), ("styles.xml", &doc.styles), ("meta.xml", &doc.meta), ("settings.xml", &doc.settings)] {
        w.stored(name, "text/xml", xml.as_bytes());
    }
    for (path, mime) in &doc.folders {
        w.folder(path, mime);
    }
    for (name, data) in &doc.files {
        w.stored(name, if name.ends_with(".xml") { "text/xml" } else { "" }, data);
    }
    w.finish()
}

/// A package as a flat document: its files in one `office:document`, the automatic styles of
/// its content and its styles together, pictures and embedded objects inline.
pub fn from_package(package: &[u8], limits: &Limits) -> Result<Vec<u8>, Error> {
    let mut z = Package::open(package, limits)?;
    let manifest = z.manifest();
    let mime = z
        .mimetype()
        .filter(|m| !m.is_empty())
        .or_else(|| manifest.media_type("/").map(str::to_string))
        .ok_or(Error::Flat("the package has no media type"))?;
    let mut bytes_of = |name: &str| -> Vec<u8> { z.read(name).ok().flatten().unwrap_or_default() };
    let mut read = |name: &str| -> String { String::from_utf8_lossy(&bytes_of(name)).into_owned() };
    let (content, styles, meta, settings) = (read("content.xml"), read("styles.xml"), read("meta.xml"), read("settings.xml"));
    let body = flat_parts(&content, &styles, &meta, &settings);
    // Pictures and formulas in the document, not beside it.
    let mut flat = String::with_capacity(body.len());
    let mut rest = body.as_str();
    while let Some(at) = rest.find("xlink:href=\"") {
        let (before, from) = rest.split_at(at);
        let target_start = "xlink:href=\"".len();
        let Some(len) = from.get(target_start..).and_then(|r| r.find('"')) else { break };
        let target = from.get(target_start..target_start + len).unwrap_or("");
        let after = from.get(target_start + len + 1..).unwrap_or("");
        let tag = before.rfind('<').and_then(|i| before.get(i..)).unwrap_or("");
        // A picture, or an embedded object's replacement picture.
        let picture = target.starts_with("Pictures/") || target.trim_start_matches("./").starts_with("ObjectReplacements/");
        // The rest of the linking element's start tag, whether it closes itself, and what follows
        // the tag (markup kept as read may have `<draw:image …></draw:image>`).
        let gt = after.find('>').unwrap_or(after.len());
        let closed = after.get(..gt).is_some_and(|t| t.ends_with('/'));
        let tag_rest = after.get(..gt).unwrap_or("").trim_end_matches('/');
        let past_tag = after.get(gt + 1..).unwrap_or("");
        // What follows the element: past its tag, or past its end tag.
        let past = |el: &str| {
            if closed { past_tag } else { past_tag.find(&format!("</{el}>")).and_then(|e| past_tag.get(e + el.len() + 3..)).unwrap_or("") }
        };
        // The link's other attributes go with it.
        let attrs: String = tag_rest.split_whitespace().filter(|a| !a.starts_with("xlink:")).map(|a| format!(" {a}")).collect();
        if tag.starts_with("<draw:image") && picture {
            // `<draw:image xlink:href="…" …/>` → `<draw:image …><office:binary-data>…`, before
            // anything else it holds.
            let data = bytes_of(target.trim_start_matches("./"));
            flat.push_str(before.trim_end());
            flat.push_str(&attrs);
            flat.push_str(&format!("><office:binary-data>{}</office:binary-data>", STANDARD.encode(&data)));
            if closed {
                flat.push_str("</draw:image>");
            }
            rest = past_tag;
        } else if tag.starts_with("<draw:object-ole") && target.starts_with("./Object ") {
            // An OLE object's file inline (§10.4.7 allows `office:binary-data` in it).
            let data = bytes_of(target.trim_start_matches("./"));
            flat.push_str(before.rfind("<draw:object-ole").and_then(|i| before.get(..i)).unwrap_or(before));
            flat.push_str(&format!("<draw:object-ole><office:binary-data>{}</office:binary-data></draw:object-ole>", STANDARD.encode(&data)));
            rest = past("draw:object-ole");
        } else if tag.starts_with("<draw:object") && target.starts_with("./Object ") {
            let dir = target.trim_start_matches("./");
            let mut text = |name: &str| String::from_utf8_lossy(&bytes_of(&format!("{dir}/{name}"))).into_owned();
            let content = text("content.xml");
            // A sub-document (a chart, a spreadsheet) goes in as an `office:document` (§3.1.2)
            // of its media type, its files together; a formula as its `math:math`.
            let math = if content.contains("<office:document-content") {
                let mime = manifest.media_type(&format!("{dir}/")).unwrap_or(crate::mime::GRAPHICS);
                let (styles, meta, settings) = (text("styles.xml"), text("meta.xml"), text("settings.xml"));
                flat_document(mime, &content, &styles, &meta, &settings)
            } else {
                content.split_once("?>").map_or(content.as_str(), |(_, m)| m).trim().to_string()
            };
            // A plain `draw:object` around it.
            flat.push_str(before.rfind("<draw:object").and_then(|i| before.get(..i)).unwrap_or(before));
            flat.push_str(&format!("<draw:object>{math}</draw:object>"));
            rest = past("draw:object");
        } else {
            flat.push_str(before);
            flat.push_str(from.get(..target_start + len + 1).unwrap_or(""));
            rest = after;
        }
    }
    flat.push_str(rest);
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document {} office:version=\"1.3\" office:mimetype=\"{}\">{flat}</office:document>\n",
        merged_namespaces(&[&content, &styles, &meta, &settings]),
        craft_xml::esc_attr(&mime)
    )
    .into_bytes())
}

/// Every namespace the parts declare (the settings' `config`, say), each prefix once.
fn merged_namespaces(parts: &[&str]) -> String {
    let mut ns: Vec<&str> = Vec::new();
    for part in parts {
        for decl in namespaces(part) {
            let prefix = decl.split('=').next().unwrap_or("");
            if !ns.iter().any(|d| d.split('=').next() == Some(prefix)) {
                ns.push(decl);
            }
        }
    }
    ns.join(" ")
}

/// What a flat document holds, from a package's parts in the order §3.1.2 gives them: one
/// font declaration list and one automatic styles list for its content and its styles together.
fn flat_parts(content: &str, styles: &str, meta: &str, settings: &str) -> String {
    let both = |name: &str| {
        let (a, b) = (element(styles, name), element(content, name));
        if a.is_empty() && b.is_empty() { String::new() } else { format!("<{name}>{}{}</{name}>", inner(a), inner(b)) }
    };
    [
        element(meta, META).to_string(),
        element(settings, SETTINGS).to_string(),
        both(FONTS),
        element(styles, STYLES).to_string(),
        both(AUTOMATIC),
        element(styles, MASTERS).to_string(),
        element(content, BODY).to_string(),
    ]
    .concat()
}

/// A sub-document's parts as one `office:document` of media type `mime`.
fn flat_document(mime: &str, content: &str, styles: &str, meta: &str, settings: &str) -> String {
    format!(
        "<office:document {} office:version=\"1.3\" office:mimetype=\"{}\">{}</office:document>",
        merged_namespaces(&[content, styles, meta, settings]),
        craft_xml::esc_attr(mime),
        flat_parts(content, styles, meta, settings)
    )
}

/// An `office:document` element taken apart into a package's `content.xml`, `styles.xml`,
/// `meta.xml` and `settings.xml` (each part's root with the document's attributes but its
/// media type). `None` when `root` is no `office:document`.
fn package_parts(root: &str) -> Option<[String; 4]> {
    if !root.starts_with("<office:document") || root.starts_with("<office:document-") {
        return None;
    }
    let tag_end = find_tag_end(root, "<office:document".len())?;
    let attrs = root.get("<office:document".len()..tag_end).map(|a| a.trim_end_matches('/'))?;
    // Without its media type, which only the flat root has (handles double/single quotes and any whitespace).
    let attrs = match find_xml_attr_span(attrs, "office:mimetype") {
        Some((start, end, _)) => format!("{}{}", attrs.get(..start).unwrap_or(""), attrs.get(end..).unwrap_or("")),
        None => attrs.to_string(),
    };
    let doc = |name: &str, parts: &[&str]| -> String {
        let body: String = parts.iter().map(|p| element(root, p)).collect();
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:{name}{attrs}>{body}</office:{name}>")
    };
    Some([
        doc("document-content", &[FONTS, AUTOMATIC, BODY]),
        doc("document-styles", &[FONTS, STYLES, AUTOMATIC, MASTERS]),
        doc("document-meta", &[META]),
        doc("document-settings", &[SETTINGS]),
    ])
}

/// The `office:mimetype` of an `office:document` element.
fn mimetype_of(root: &str) -> Option<String> {
    let tag_end = find_tag_end(root, 0)?;
    let tag = root.get(..tag_end)?;
    let after_name = tag.strip_prefix("<office:document")?;
    if !after_name.chars().next().is_some_and(|c| c.is_whitespace()) {
        return None;
    }
    let attrs = after_name.trim_end_matches('/');
    let (_, _, val) = find_xml_attr_span(attrs, "office:mimetype")?;
    Some(craft_xml::unescape(val))
}

/// The namespace declarations (`xmlns:p="…"`) on the root element of `xml`.
fn namespaces(xml: &str) -> Vec<&str> {
    let start = xml.find("<office:").unwrap_or(0);
    let tag = find_tag_end(xml, start).and_then(|e| xml.get(start..e)).unwrap_or("");
    let mut out = Vec::new();
    let mut rest = tag;
    while let Some(i) = rest.find("xmlns:") {
        let from = rest.get(i..).unwrap_or("");
        // `xmlns:p="…"` or `xmlns:p='…'`: up to the matching closing quote.
        let Some(q1) = from.find(['"', '\'']) else { break };
        let Some(quote) = from.as_bytes().get(q1).copied() else { break };
        let Some(q2) = from.get(q1 + 1..).and_then(|r| r.find(quote as char)) else { break };
        out.push(from.get(..q1 + 1 + q2 + 1).unwrap_or(""));
        rest = from.get(q1 + 1 + q2 + 1..).unwrap_or("");
    }
    out
}

#[cfg(test)]
mod element_tests {
    use super::{element, inline_object, mimetype_of, package_parts};

    /// An element ends at its own close tag however many elements of its name it holds side by
    /// side (inline objects' own `office:body`s), not after a count of tags.
    #[test]
    fn an_element_holding_many_of_its_name_ends_at_its_own_close() {
        let inner = "<office:body><text:p>x</text:p></office:body>".repeat(1200);
        let outer = format!("<office:body>{inner}</office:body>");
        let xml = format!("<office:document>{outer}<office:settings/></office:document>");
        assert_eq!(element(&xml, "office:body"), outer);
        // Nested deeper than any XML here: malformed, to the end, as an unclosed one.
        let deep = format!("{}{}", "<office:body>".repeat(600), "</office:body>".repeat(600));
        assert_eq!(element(&deep, "office:body"), deep);
        assert_eq!(element("<office:body><x/>", "office:body"), "<office:body><x/>");
    }

    #[test]
    fn handles_quoted_gt_leading_comments_single_quoted_mimetype_and_unclosed_tag_floods() {
        let xml = "<!-- template for <office:document> -->\n<office:document xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:x=\"urn:example\" x:note=\"a>b\"\n\toffice:mimetype='application/vnd.oasis.opendocument.text'><office:body><office:text><text:p>Hello</text:p></office:text></office:body></office:document>";
        let root = element(xml, "office:document");
        assert!(root.starts_with("<office:document "));
        assert_eq!(mimetype_of(root).as_deref(), Some("application/vnd.oasis.opendocument.text"));
        let parts = package_parts(root);
        assert!(parts.is_some());
        if let Some([content, _, _, _]) = parts {
            assert!(content.contains("<text:p>Hello</text:p>"));
            assert!(!content.contains("office:mimetype="));
        }

        // Linear-time guard against unclosed-tag O(N^2) floods (A6-7).
        let unclosed_docs = format!("<office:document>{}", "<office:document ".repeat(50_000));
        assert!(element(&unclosed_docs, "office:document").starts_with("<office:document>"));
        let unclosed_objs = format!("{}/>", "<draw:object ".repeat(50_000));
        assert_eq!(inline_object(&unclosed_objs), None);

        // XML comments and CDATA mentioning `<office:binary-data>` must not hijack `take_out` (B7-5).
        let commented = concat!(
            "<office:document xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" ",
            "xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" ",
            "xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" ",
            "office:mimetype=\"application/vnd.oasis.opendocument.text\">",
            "<office:body><office:text>",
            "<!-- note: <office:binary-data> placeholder -->",
            "<text:p>Important text</text:p>",
            "<text:p><draw:frame><draw:image><office:binary-data>iVBORw0KGgo=</office:binary-data></draw:image></draw:frame></text:p>",
            "<text:p>Trailing text</text:p>",
            "</office:text></office:body></office:document>"
        );
        let split_res = super::split(commented.as_bytes(), &crate::Limits::DEFAULT);
        assert!(split_res.is_ok());
        if let Ok(doc) = split_res {
            assert!(doc.content.contains("Important text"));
            assert!(doc.content.contains("Trailing text"));
            assert_eq!(doc.files.len(), 1);
        }
    }
}
