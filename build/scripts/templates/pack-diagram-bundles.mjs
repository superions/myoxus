#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-or-later
// Deterministic builder and verifier for canonical Myoxus diagram template bundles.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdir, readdir, readFile, stat, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { crc32, deflateRawSync } from "node:zlib";

const ROOT = fileURLToPath(new URL("../../../", import.meta.url));
const DIAGRAMS_ROOT = path.join(ROOT, "server/templates/diagrams");
const SRC_ROOT = path.join(DIAGRAMS_ROOT, "src");

const MAX_DIAGRAM_TEMPLATES_PER_BUNDLE = 128;
const MAX_DIAGRAM_TEMPLATE_ID_LENGTH = 128;
const MAX_DIAGRAM_SOURCE_BYTES = 2 * 1024 * 1024;
const MAX_DIAGRAM_PREVIEW_SVG_BYTES = 1024 * 1024;
const MAX_DIAGRAM_TAGS = 24;
const MAX_ZIP_ENTRIES = 512;
const DIAGRAM_COVER_PREVIEW_PATH = "previews/cover.svg";
const REQUIRED_LOCALES = ["de", "es", "fr"];

const CANONICAL_MERMAID_DIAGRAM_TYPES = new Set([
  "flowchart",
  "sequenceDiagram",
  "stateDiagram-v2",
  "classDiagram",
  "erDiagram",
  "architecture",
  "c4",
  "block",
  "requirementDiagram",
  "mindmap",
  "gitGraph",
  "gantt",
  "timeline",
  "kanban",
  "journey",
  "packet",
  "pie",
  "quadrantChart",
  "radar",
  "sankey",
  "xychart",
  "treemap",
]);

const VALID_CATEGORIES = new Set(["processes", "software", "planning", "data"]);
const VALID_COMPLEXITIES = new Set(["starter", "advanced"]);
const SLUG_RE = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;
const SEMVER_RE =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;

const utf8Decoder = new TextDecoder("utf-8", { fatal: true });

function compareCodeUnits(a, b) {
  return a < b ? -1 : a > b ? 1 : 0;
}

function sha256Hex(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

function sha256Utf8(text) {
  return sha256Hex(Buffer.from(text, "utf8"));
}

function decodeStrictUtf8(bytes, label) {
  try {
    return utf8Decoder.decode(bytes);
  } catch (error) {
    throw new Error(`${label}: invalid UTF-8 (${error.message})`);
  }
}

function isValidSlug(value) {
  return typeof value === "string" && SLUG_RE.test(value);
}

function isSafeSourcePath(relPath, format) {
  const ext = format === "mermaid" ? ".mmd" : ".bpmn";
  if (
    typeof relPath !== "string" ||
    relPath.length === 0 ||
    relPath.length > 256 ||
    relPath.includes("\\") ||
    relPath.includes(":") ||
    !relPath.startsWith("templates/") ||
    !relPath.endsWith(ext)
  ) {
    return false;
  }
  const segments = relPath.split("/");
  if (segments.length !== 2 || segments[0] !== "templates") return false;
  const file = segments[1];
  if (file.length <= ext.length) return false;
  return isValidSlug(file.slice(0, -ext.length));
}

function isSafePreviewSvgPath(relPath) {
  if (
    typeof relPath !== "string" ||
    relPath.length === 0 ||
    relPath.length > 256 ||
    relPath.includes("\\") ||
    relPath.includes(":") ||
    !relPath.startsWith("previews/") ||
    !relPath.endsWith(".svg")
  ) {
    return false;
  }
  const segments = relPath.split("/");
  if (segments.length !== 2 || segments[0] !== "previews") return false;
  const file = segments[1];
  if (file.length <= 4) return false;
  return isValidSlug(file.slice(0, -4));
}

function firstMermaidDirectiveToken(source) {
  let text = source.startsWith("\uFEFF") ? source.slice(1) : source;
  const trimmedStart = text.trimStart();
  if (trimmedStart.startsWith("---\n") || trimmedStart.startsWith("---\r\n")) {
    const afterOpen = trimmedStart.slice(3).replace(/^[\r\n]+/, "");
    const lines = afterOpen.split(/(?<=\n)/);
    let offset = 0;
    let foundClose = false;
    for (const line of lines) {
      offset += line.length;
      if (line.trim() === "---") {
        foundClose = true;
        break;
      }
    }
    if (foundClose) {
      text = afterOpen.slice(offset);
    }
  }

  let inDirectiveBlock = false;
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (inDirectiveBlock) {
      if (line.includes("}%%")) inDirectiveBlock = false;
      continue;
    }
    if (!line) continue;
    if (line.startsWith("%%{")) {
      if (!line.includes("}%%")) inDirectiveBlock = true;
      continue;
    }
    if (line.startsWith("%%")) continue;
    return line.split(/[\s:(]/)[0] || null;
  }
  return null;
}

function mermaidHeaderMatchesFamily(diagramType, token) {
  switch (diagramType) {
    case "flowchart":
      return (
        token === "flowchart" ||
        token === "flowchart-elk" ||
        token === "flowchart-v2" ||
        token === "graph"
      );
    case "sequenceDiagram":
      return token === "sequenceDiagram";
    case "stateDiagram-v2":
      return token === "stateDiagram-v2" || token === "stateDiagram";
    case "classDiagram":
      return token === "classDiagram" || token === "classDiagram-v2";
    case "erDiagram":
      return token === "erDiagram";
    case "architecture":
      return token === "architecture-beta" || token === "architecture";
    case "c4":
      return (
        token === "C4Context" ||
        token === "C4Container" ||
        token === "C4Component" ||
        token === "C4Dynamic" ||
        token === "C4Deployment"
      );
    case "block":
      return token === "block-beta" || token === "block";
    case "requirementDiagram":
      return token === "requirementDiagram";
    case "mindmap":
      return token === "mindmap";
    case "gitGraph":
      return token === "gitGraph";
    case "gantt":
      return token === "gantt";
    case "timeline":
      return token === "timeline";
    case "kanban":
      return token === "kanban";
    case "journey":
      return token === "journey";
    case "packet":
      return token === "packet-beta" || token === "packet";
    case "pie":
      return token === "pie";
    case "quadrantChart":
      return token === "quadrantChart";
    case "radar":
      return token === "radar-beta" || token === "radar";
    case "sankey":
      return token === "sankey-beta" || token === "sankey";
    case "xychart":
      return token === "xychart-beta" || token === "xychart";
    case "treemap":
      return token === "treemap-beta" || token === "treemap";
    default:
      return false;
  }
}

function validateMermaidSource(bytes, diagramType, label) {
  assert(
    bytes.length > 0 && bytes.length <= MAX_DIAGRAM_SOURCE_BYTES,
    `${label}: Mermaid source must be non-empty and <= 2 MiB`,
  );
  const text = decodeStrictUtf8(bytes, label);
  const token = firstMermaidDirectiveToken(text);
  assert(token, `${label}: missing Mermaid diagram directive header`);
  assert(
    mermaidHeaderMatchesFamily(diagramType, token),
    `${label}: header '${token}' does not match diagramType '${diagramType}'`,
  );
}

function validateXmlAttributes(attrPart, label, qName) {
  const seenAttrs = new Set();
  let pos = 0;
  const len = attrPart.length;
  while (pos < len) {
    const wsStart = pos;
    while (pos < len && /\s/.test(attrPart[pos])) pos += 1;
    if (pos >= len) break;
    assert(
      pos > wsStart,
      `${label}: missing whitespace between attributes on <${qName}>`,
    );
    const nameStart = pos;
    while (pos < len && !/[\s=]/.test(attrPart[pos])) pos += 1;
    const attrName = attrPart.slice(nameStart, pos);
    assert(
      /^[A-Za-z_][\w:.-]*$/.test(attrName),
      `${label}: invalid XML attribute name '${attrName}' on <${qName}>`,
    );
    assert(
      !seenAttrs.has(attrName),
      `${label}: duplicate XML attribute '${attrName}' on <${qName}>`,
    );
    seenAttrs.add(attrName);
    while (pos < len && /\s/.test(attrPart[pos])) pos += 1;
    assert(
      attrPart[pos] === "=",
      `${label}: missing '=' after attribute '${attrName}' on <${qName}>`,
    );
    pos += 1;
    while (pos < len && /\s/.test(attrPart[pos])) pos += 1;
    const quote = attrPart[pos];
    assert(
      quote === '"' || quote === "'",
      `${label}: attribute '${attrName}' on <${qName}> must be quoted`,
    );
    pos += 1;
    const valEnd = attrPart.indexOf(quote, pos);
    assert(
      valEnd !== -1,
      `${label}: unclosed quote in attribute '${attrName}' on <${qName}>`,
    );
    const attrVal = attrPart.slice(pos, valEnd);
    assert(
      !attrVal.includes("<"),
      `${label}: illegal '<' in attribute '${attrName}' on <${qName}>`,
    );
    pos = valEnd + 1;
  }
}

/**
 * Lightweight strict XML tag/structure scanner for BPMN and SVG authoring checks.
 * Rejects malformed tags/attributes, mismatched end tags, multi-root XML, unclosed roots,
 * and DOCTYPE/ENTITY declarations.
 */
function inspectWellFormedXml(text, label) {
  const clean = text.startsWith("\uFEFF") ? text.slice(1) : text;
  const lower = clean.toLowerCase();
  assert(
    !lower.includes("<!doctype") && !lower.includes("<!entity"),
    `${label}: DOCTYPE and ENTITY declarations are forbidden`,
  );

  const stack = [];
  let rootName = null;
  let rootRawTag = null;
  let rootClosed = false;
  const seenLocalNames = new Set();
  const seenElements = [];
  const processingInstructions = [];
  const styleBlocks = [];
  let styleDepth = 0;
  let currentStyle = "";

  let i = 0;
  const n = clean.length;
  while (i < n) {
    const lt = clean.indexOf("<", i);
    const textEnd = lt === -1 ? n : lt;
    if (textEnd > i) {
      const textChunk = clean.slice(i, textEnd);
      if (stack.length === 0) {
        assert(
          textChunk.trim().length === 0,
          `${label}: unexpected character data outside XML root element`,
        );
      } else if (styleDepth > 0) {
        currentStyle += textChunk;
      }
    }
    if (lt === -1) break;
    if (clean.startsWith("<!--", lt)) {
      const end = clean.indexOf("-->", lt + 4);
      assert(end !== -1, `${label}: unclosed XML comment`);
      i = end + 3;
      continue;
    }
    if (clean.startsWith("<![CDATA[", lt)) {
      const end = clean.indexOf("]]>", lt + 9);
      assert(end !== -1, `${label}: unclosed CDATA section`);
      assert(stack.length > 0, `${label}: CDATA outside XML root element`);
      if (styleDepth > 0) {
        currentStyle += clean.slice(lt + 9, end);
      }
      i = end + 3;
      continue;
    }
    if (clean.startsWith("<?", lt)) {
      const end = clean.indexOf("?>", lt + 2);
      assert(end !== -1, `${label}: unclosed XML processing instruction`);
      processingInstructions.push(clean.slice(lt, end + 2));
      i = end + 2;
      continue;
    }

    // Find matching '>' outside quotes.
    let j = lt + 1;
    let quote = "";
    while (j < n) {
      const ch = clean[j];
      if (quote) {
        if (ch === quote) quote = "";
      } else if (ch === '"' || ch === "'") {
        quote = ch;
      } else if (ch === ">") {
        break;
      }
      j += 1;
    }
    assert(j < n && clean[j] === ">", `${label}: unclosed XML tag`);
    const tagBody = clean.slice(lt + 1, j).trim();
    assert(tagBody.length > 0, `${label}: empty XML tag`);

    if (tagBody.startsWith("/")) {
      const closeName = tagBody.slice(1).trim();
      const expected = stack.pop();
      assert.equal(
        closeName,
        expected,
        `${label}: mismatched closing tag </${closeName}> (expected </${expected ?? "EOF"}>)`,
      );
      const closeLocal = (
        closeName.includes(":")
          ? closeName.slice(closeName.lastIndexOf(":") + 1)
          : closeName
      ).toLowerCase();
      if (closeLocal === "style" && styleDepth > 0) {
        styleDepth -= 1;
        if (styleDepth === 0) {
          styleBlocks.push(currentStyle);
          currentStyle = "";
        }
      }
      if (stack.length === 0) {
        rootClosed = true;
      }
    } else {
      assert(!rootClosed, `${label}: multiple XML root elements are forbidden`);
      const selfClosing = tagBody.endsWith("/");
      const inner = selfClosing ? tagBody.slice(0, -1).trim() : tagBody;
      const spaceIdx = inner.search(/[\s/]/);
      const qName = spaceIdx === -1 ? inner : inner.slice(0, spaceIdx);
      const attrPart = spaceIdx === -1 ? "" : inner.slice(spaceIdx);
      assert(
        /^[A-Za-z_][\w:.-]*$/.test(qName),
        `${label}: invalid XML element name '${qName}'`,
      );
      validateXmlAttributes(attrPart, label, qName);
      const localName = qName.includes(":")
        ? qName.slice(qName.lastIndexOf(":") + 1)
        : qName;
      if (rootName === null) {
        rootName = localName;
        rootRawTag = inner;
      }
      seenLocalNames.add(localName);
      seenElements.push({ qName, localName, attrPart });
      if (selfClosing) {
        if (stack.length === 0) {
          rootClosed = true;
        }
      } else {
        stack.push(qName);
        assert(stack.length <= 128, `${label}: XML nesting depth exceeds 128`);
        if (localName.toLowerCase() === "style") {
          styleDepth += 1;
        }
      }
    }
    i = j + 1;
  }

  assert.equal(
    stack.length,
    0,
    `${label}: unclosed XML element(s): ${stack.join(", ")}`,
  );
  assert(rootName !== null, `${label}: missing XML root element`);
  return {
    rootName,
    rootRawTag,
    seenLocalNames,
    seenElements,
    processingInstructions,
    styleBlocks,
  };
}

function validateBpmnSource(bytes, label) {
  const BPMN_NS = "http://www.omg.org/spec/BPMN/20100524/MODEL";
  assert(
    bytes.length > 0 && bytes.length <= MAX_DIAGRAM_SOURCE_BYTES,
    `${label}: BPMN source must be non-empty and <= 2 MiB`,
  );
  const text = decodeStrictUtf8(bytes, label);
  const { rootName, rootRawTag, seenLocalNames } = inspectWellFormedXml(
    text,
    label,
  );
  assert.equal(
    rootName,
    "definitions",
    `${label}: BPMN XML root element must be <definitions>`,
  );
  assert(
    rootRawTag.includes(`"${BPMN_NS}"`) || rootRawTag.includes(`'${BPMN_NS}'`),
    `${label}: BPMN XML root must declare namespace ${BPMN_NS}`,
  );
  assert(
    seenLocalNames.has("process"),
    `${label}: BPMN XML must declare at least one <process>`,
  );
  assert(
    seenLocalNames.has("BPMNDiagram"),
    `${label}: BPMN XML must declare <bpmndi:BPMNDiagram> geometry`,
  );
}

function stripAsciiWhitespaceAndControl(value) {
  let out = "";
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code <= 0x20 || code === 0x7f) continue;
    out += value[i];
  }
  return out;
}

function hasForbiddenSvgFragmentChar(value) {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    const ch = value[i];
    if (
      code <= 0x20 ||
      code === 0x7f ||
      ch === "'" ||
      ch === '"' ||
      ch === "(" ||
      ch === ")" ||
      ch === "\\"
    ) {
      return true;
    }
  }
  return false;
}

function validateStaticSvgCss(css, label, context) {
  assert(
    !/\/\*|\*\/|\\/.test(css),
    `${label}: SVG ${context} must not contain CSS comments or escape sequences`,
  );
  const lower = css.toLowerCase();
  const compact = stripAsciiWhitespaceAndControl(lower);
  for (const forbidden of [
    "@import",
    "javascript:",
    "vbscript:",
    "data:text/html",
    "expression(",
    "image-set(",
    "-webkit-image-set(",
    "image(",
    "cross-fade(",
    "http://",
    "https://",
  ]) {
    assert(
      !lower.includes(forbidden) && !compact.includes(forbidden),
      `${label}: SVG ${context} must not contain forbidden CSS construct '${forbidden}'`,
    );
  }
  const urlCallRe = /url\s*\(/gi;
  let urlMatch;
  while ((urlMatch = urlCallRe.exec(css)) !== null) {
    const openIdx = urlMatch.index + urlMatch[0].length;
    const closeIdx = css.indexOf(")", openIdx);
    assert(closeIdx !== -1, `${label}: SVG ${context} contains unclosed url(`);
    const rawTarget = css.slice(openIdx, closeIdx).trim();
    const unquoted =
      (rawTarget.startsWith('"') && rawTarget.endsWith('"')) ||
      (rawTarget.startsWith("'") && rawTarget.endsWith("'"))
        ? rawTarget.slice(1, -1).trim()
        : rawTarget;
    assert(
      unquoted.startsWith("#") &&
        unquoted.length > 1 &&
        !hasForbiddenSvgFragmentChar(unquoted),
      `${label}: SVG ${context} url(...) must reference a local #id fragment`,
    );
  }
}

function validateStaticSvgPreview(bytes, label) {
  assert(
    bytes.length > 0 && bytes.length <= MAX_DIAGRAM_PREVIEW_SVG_BYTES,
    `${label}: SVG preview must be non-empty and <= 1 MiB`,
  );
  assert(
    !(bytes[0] === 0x1f && bytes[1] === 0x8b),
    `${label}: compressed SVGZ previews are not allowed`,
  );
  const text = decodeStrictUtf8(bytes, label);
  const lower = text.toLowerCase();
  for (const forbidden of [
    "<!doctype",
    "<!entity",
    "<script",
    "</script",
    "<foreignobject",
    "</foreignobject",
    "javascript:",
    "vbscript:",
    "data:text/html",
    "@import",
  ]) {
    assert(
      !lower.includes(forbidden),
      `${label}: SVG preview contains forbidden construct '${forbidden}'`,
    );
  }

  const {
    rootName,
    rootRawTag,
    seenElements,
    processingInstructions,
    styleBlocks,
  } = inspectWellFormedXml(text, label);
  assert.equal(
    processingInstructions.length,
    0,
    `${label}: SVG preview must not contain XML processing instructions`,
  );
  assert.equal(
    rootName.toLowerCase(),
    "svg",
    `${label}: SVG preview root must be <svg>`,
  );
  assert(
    rootRawTag.includes('xmlns="http://www.w3.org/2000/svg"'),
    `${label}: SVG preview root must declare xmlns="http://www.w3.org/2000/svg"`,
  );
  assert(
    /\bviewBox\s*=\s*"[^"]+"/.test(rootRawTag),
    `${label}: SVG preview root must declare explicit viewBox`,
  );

  for (const css of styleBlocks) {
    validateStaticSvgCss(css, label, "<style>");
  }

  for (const { localName, attrPart } of seenElements) {
    const tagLower = localName.toLowerCase();
    assert(
      ![
        "script",
        "foreignobject",
        "iframe",
        "object",
        "embed",
        "text",
        "a",
        "set",
        "handler",
      ].includes(tagLower) && !tagLower.startsWith("animate"),
      `${label}: SVG preview contains disallowed element <${tagLower}>`,
    );
    const attrRe = /([A-Za-z_][\w:.-]*)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
    let match;
    while ((match = attrRe.exec(attrPart)) !== null) {
      const attrName = match[1];
      const attrLocal = (
        attrName.includes(":")
          ? attrName.slice(attrName.lastIndexOf(":") + 1)
          : attrName
      ).toLowerCase();
      const rawAttrVal = match[2] ?? match[3] ?? "";
      const attrVal = rawAttrVal.trim().toLowerCase();
      assert(
        !attrLocal.startsWith("on"),
        `${label}: SVG preview contains forbidden event attribute '${attrLocal}'`,
      );
      if (attrLocal === "style") {
        validateStaticSvgCss(rawAttrVal, label, "style attribute");
      }
      if (
        attrLocal === "href" ||
        attrLocal === "src" ||
        attrLocal === "style"
      ) {
        assert(
          !attrVal.includes("http://") &&
            !attrVal.includes("https://") &&
            !attrVal.startsWith("//") &&
            !attrVal.includes("file://") &&
            !attrVal.includes("url(//") &&
            !attrVal.includes('url("//') &&
            !attrVal.includes("url('//"),
          `${label}: SVG preview contains forbidden external URL in '${attrLocal}'`,
        );
      }
    }
  }
}

function validateLocales(locales, label) {
  assert(
    locales && typeof locales === "object" && !Array.isArray(locales),
    `${label}: locales object is required`,
  );
  const normalized = {};
  for (const locale of Object.keys(locales).sort(compareCodeUnits)) {
    const entry = locales[locale];
    assert(
      entry &&
        typeof entry === "object" &&
        typeof entry.title === "string" &&
        entry.title.trim().length > 0 &&
        typeof entry.description === "string" &&
        entry.description.trim().length > 0,
      `${label}: locale '${locale}' must declare non-empty title and description`,
    );
    normalized[locale] = {
      title: entry.title,
      description: entry.description,
    };
  }
  for (const required of REQUIRED_LOCALES) {
    assert(
      Object.hasOwn(normalized, required),
      `${label}: missing required locale '${required}'`,
    );
  }
  return normalized;
}

/**
 * Matches Rust `myoxus_application::template_registry::bundle::canonical_diagram_payload_bytes`.
 */
function canonicalDiagramPayloadBytes(manifest, coverBytes) {
  const lines = [
    "myoxus-diagram-bundle-v1",
    `template_id:${manifest.template_id}`,
    `version:${manifest.version}`,
    `format:${manifest.diagram.format}`,
    `title_sha256:${sha256Utf8(manifest.title)}`,
    `description_sha256:${sha256Utf8(manifest.description ?? "")}`,
  ];
  if (coverBytes) {
    const coverPath = manifest.preview_path ?? "previews/cover.svg";
    lines.push(`cover:${coverPath}:${sha256Hex(coverBytes)}`);
  }
  const sortedEntries = [...manifest.diagram.templates].sort(
    (a, b) =>
      compareCodeUnits(a.sourcePath, b.sourcePath) ||
      compareCodeUnits(a.id, b.id),
  );
  for (const entry of sortedEntries) {
    lines.push(
      [
        "entry",
        entry.sourcePath,
        entry.sourceSha256,
        entry.previewPath ?? "-",
        entry.previewSha256 ?? "-",
        entry.id,
        entry.diagramType,
        entry.category,
        entry.complexity,
        sha256Utf8(entry.title),
        sha256Utf8(entry.description),
      ].join(":"),
    );
  }
  return Buffer.from(`${lines.join("\n")}\n`, "utf8");
}

/**
 * Self-contained deterministic ZIP writer (timezone-independent 1980-01-01 00:00:00 DOS date,
 * normalized Unix 0644 permissions, sorted entry names, UTF-8 filename flag, deflate level 9).
 */
function buildDeterministicZip(entryList) {
  const sorted = [...entryList].sort(([a], [b]) => compareCodeUnits(a, b));
  const localParts = [];
  const centralParts = [];
  let offset = 0;

  // Fixed DOS timestamp: 1980-01-01 00:00:00 (completely timezone-independent).
  const DOS_TIME = 0x0000;
  const DOS_DATE = 0x0021;
  const UTF8_FLAG = 0x0800;
  const VERSION_MADE_BY = 0x0314; // Unix + ZIP 2.0
  const VERSION_NEEDED = 20;
  const EXTERNAL_ATTR_FILE_0644 = (0o100644 << 16) >>> 0;

  for (const [name, rawBuffer] of sorted) {
    const nameBytes = Buffer.from(name, "utf8");
    const raw = Buffer.isBuffer(rawBuffer)
      ? rawBuffer
      : Buffer.from(rawBuffer, "utf8");
    const checksum = crc32(raw) >>> 0;
    const deflated = deflateRawSync(raw, { level: 9 });
    const useDeflate = deflated.length < raw.length;
    const method = useDeflate ? 8 : 0;
    const payload = useDeflate ? deflated : raw;

    const localHeader = Buffer.alloc(30);
    localHeader.writeUInt32LE(0x04034b50, 0);
    localHeader.writeUInt16LE(VERSION_NEEDED, 4);
    localHeader.writeUInt16LE(UTF8_FLAG, 6);
    localHeader.writeUInt16LE(method, 8);
    localHeader.writeUInt16LE(DOS_TIME, 10);
    localHeader.writeUInt16LE(DOS_DATE, 12);
    localHeader.writeUInt32LE(checksum, 14);
    localHeader.writeUInt32LE(payload.length, 18);
    localHeader.writeUInt32LE(raw.length, 22);
    localHeader.writeUInt16LE(nameBytes.length, 26);
    localHeader.writeUInt16LE(0, 28);

    const centralHeader = Buffer.alloc(46);
    centralHeader.writeUInt32LE(0x02014b50, 0);
    centralHeader.writeUInt16LE(VERSION_MADE_BY, 4);
    centralHeader.writeUInt16LE(VERSION_NEEDED, 6);
    centralHeader.writeUInt16LE(UTF8_FLAG, 8);
    centralHeader.writeUInt16LE(method, 10);
    centralHeader.writeUInt16LE(DOS_TIME, 12);
    centralHeader.writeUInt16LE(DOS_DATE, 14);
    centralHeader.writeUInt32LE(checksum, 16);
    centralHeader.writeUInt32LE(payload.length, 20);
    centralHeader.writeUInt32LE(raw.length, 24);
    centralHeader.writeUInt16LE(nameBytes.length, 28);
    centralHeader.writeUInt16LE(0, 30);
    centralHeader.writeUInt16LE(0, 32);
    centralHeader.writeUInt16LE(0, 34);
    centralHeader.writeUInt16LE(0, 36);
    centralHeader.writeUInt32LE(EXTERNAL_ATTR_FILE_0644, 38);
    centralHeader.writeUInt32LE(offset, 42);

    localParts.push(localHeader, nameBytes, payload);
    centralParts.push(centralHeader, nameBytes);
    offset += localHeader.length + nameBytes.length + payload.length;
  }

  const centralDir = Buffer.concat(centralParts);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(sorted.length, 8);
  eocd.writeUInt16LE(sorted.length, 10);
  eocd.writeUInt32LE(centralDir.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);

  return Buffer.concat([...localParts, centralDir, eocd]);
}

async function listDirectFiles(dirPath) {
  try {
    const entries = await readdir(dirPath, { withFileTypes: true });
    return entries
      .filter((entry) => entry.isFile())
      .map((entry) => entry.name)
      .sort(compareCodeUnits);
  } catch (error) {
    if (error.code === "ENOENT") return [];
    throw error;
  }
}

async function packOneBundle(bundleDirName, checkMode) {
  const srcDir = path.join(SRC_ROOT, bundleDirName);
  const sourceManifestPath = path.join(srcDir, "manifest.source.json");
  const rawSource = JSON.parse(await readFile(sourceManifestPath, "utf8"));
  const label = `diagrams/src/${bundleDirName}`;

  assert.equal(
    rawSource.schema_version,
    1,
    `${label}: schema_version must be 1`,
  );
  assert.equal(rawSource.kind, "diagram", `${label}: kind must be "diagram"`);
  assert(
    isValidSlug(rawSource.template_id),
    `${label}: template_id must be a valid slug`,
  );
  assert.equal(
    rawSource.template_id,
    bundleDirName,
    `${label}: template_id must match directory name`,
  );
  assert(
    typeof rawSource.version === "string" && SEMVER_RE.test(rawSource.version),
    `${label}: version must be valid semver`,
  );
  assert(
    typeof rawSource.title === "string" && rawSource.title.trim().length > 0,
    `${label}: title is required`,
  );
  assert(
    typeof rawSource.description === "string" &&
      rawSource.description.trim().length > 0,
    `${label}: description is required`,
  );
  assert(
    typeof rawSource.category === "string" &&
      rawSource.category.trim().length > 0,
    `${label}: category is required`,
  );
  assert(
    Array.isArray(rawSource.tags) &&
      rawSource.tags.length > 0 &&
      rawSource.tags.every(
        (tag) => typeof tag === "string" && tag.trim().length > 0,
      ),
    `${label}: non-empty tags array is required`,
  );
  if (rawSource.locale !== undefined) {
    assert(
      typeof rawSource.locale === "string" &&
        rawSource.locale.trim().length > 0,
      `${label}: locale must be a non-empty string when present`,
    );
  }
  const bundleLocales = validateLocales(rawSource.locales, label);

  assert(
    rawSource.diagram && typeof rawSource.diagram === "object",
    `${label}: diagram section is required`,
  );
  const format = rawSource.diagram.format;
  assert(
    format === "mermaid" || format === "bpmn",
    `${label}: diagram.format must be "mermaid" or "bpmn"`,
  );
  assert(
    Array.isArray(rawSource.diagram.templates) &&
      rawSource.diagram.templates.length >= 1 &&
      rawSource.diagram.templates.length <= MAX_DIAGRAM_TEMPLATES_PER_BUNDLE,
    `${label}: diagram.templates must have 1..${MAX_DIAGRAM_TEMPLATES_PER_BUNDLE} entries`,
  );

  const zipEntries = [];
  const declaredTemplateFiles = new Set();
  const declaredPreviewFiles = new Set();

  let coverBytes = null;
  let coverPath;
  if (rawSource.preview_path !== undefined && rawSource.preview_path !== null) {
    assert(
      isSafePreviewSvgPath(rawSource.preview_path),
      `${label}: invalid preview_path '${rawSource.preview_path}'`,
    );
    coverPath = rawSource.preview_path;
    coverBytes = await readFile(path.join(srcDir, coverPath));
    validateStaticSvgPreview(coverBytes, `${label}/${coverPath}`);
    zipEntries.push([coverPath, coverBytes]);
    declaredPreviewFiles.add(path.basename(coverPath));
  }

  const seenIds = new Set();
  const seenSourcePaths = new Set();
  const compiledTemplates = [];

  for (const rawEntry of rawSource.diagram.templates) {
    assert(
      isValidSlug(rawEntry.id) &&
        rawEntry.id.length <= MAX_DIAGRAM_TEMPLATE_ID_LENGTH,
      `${label}: invalid template id '${rawEntry.id}' (must be a valid slug <= ${MAX_DIAGRAM_TEMPLATE_ID_LENGTH} chars)`,
    );
    assert(
      !seenIds.has(rawEntry.id),
      `${label}: duplicate id '${rawEntry.id}'`,
    );
    seenIds.add(rawEntry.id);

    const entryLabel = `${label}[${rawEntry.id}]`;
    if (format === "mermaid") {
      assert(
        CANONICAL_MERMAID_DIAGRAM_TYPES.has(rawEntry.diagramType),
        `${entryLabel}: unsupported Mermaid diagramType '${rawEntry.diagramType}'`,
      );
    } else {
      assert.equal(
        rawEntry.diagramType,
        "bpmn",
        `${entryLabel}: BPMN template diagramType must be "bpmn"`,
      );
    }
    assert(
      VALID_CATEGORIES.has(rawEntry.category),
      `${entryLabel}: invalid category '${rawEntry.category}'`,
    );
    assert(
      VALID_COMPLEXITIES.has(rawEntry.complexity),
      `${entryLabel}: invalid complexity '${rawEntry.complexity}'`,
    );
    assert(
      typeof rawEntry.title === "string" && rawEntry.title.trim().length > 0,
      `${entryLabel}: title is required`,
    );
    assert(
      typeof rawEntry.description === "string" &&
        rawEntry.description.trim().length > 0,
      `${entryLabel}: description is required`,
    );
    const entryLocales = validateLocales(rawEntry.locales, entryLabel);
    const tags = rawEntry.tags ?? [];
    assert(
      Array.isArray(tags) &&
        tags.length <= MAX_DIAGRAM_TAGS &&
        tags.every((tag) => typeof tag === "string" && tag.trim().length > 0),
      `${entryLabel}: invalid tags`,
    );

    const sourcePath = rawEntry.sourcePath;
    assert(
      isSafeSourcePath(sourcePath, format),
      `${entryLabel}: unsafe sourcePath '${sourcePath}'`,
    );
    assert(
      !seenSourcePaths.has(sourcePath),
      `${entryLabel}: duplicate sourcePath '${sourcePath}'`,
    );
    seenSourcePaths.add(sourcePath);

    const sourceBytes = await readFile(path.join(srcDir, sourcePath));
    if (format === "mermaid") {
      validateMermaidSource(sourceBytes, rawEntry.diagramType, entryLabel);
    } else {
      validateBpmnSource(sourceBytes, entryLabel);
    }
    const sourceSha256 = sha256Hex(sourceBytes);
    zipEntries.push([sourcePath, sourceBytes]);
    declaredTemplateFiles.add(path.basename(sourcePath));

    const compiledEntry = {
      id: rawEntry.id,
      diagramType: rawEntry.diagramType,
      category: rawEntry.category,
      complexity: rawEntry.complexity,
      title: rawEntry.title,
      description: rawEntry.description,
      locales: entryLocales,
      ...(tags.length > 0 ? { tags } : {}),
      sourcePath,
      sourceSha256,
    };

    if (rawEntry.previewPath !== undefined && rawEntry.previewPath !== null) {
      assert(
        isSafePreviewSvgPath(rawEntry.previewPath),
        `${entryLabel}: unsafe previewPath '${rawEntry.previewPath}'`,
      );
      assert(
        rawEntry.previewPath !== DIAGRAM_COVER_PREVIEW_PATH &&
          rawEntry.previewPath !== coverPath,
        `${entryLabel}: previewPath '${rawEntry.previewPath}' is reserved for the bundle cover preview`,
      );
      const previewBytes = await readFile(
        path.join(srcDir, rawEntry.previewPath),
      );
      validateStaticSvgPreview(
        previewBytes,
        `${entryLabel}/${rawEntry.previewPath}`,
      );
      compiledEntry.previewPath = rawEntry.previewPath;
      compiledEntry.previewSha256 = sha256Hex(previewBytes);
      if (!declaredPreviewFiles.has(path.basename(rawEntry.previewPath))) {
        zipEntries.push([rawEntry.previewPath, previewBytes]);
        declaredPreviewFiles.add(path.basename(rawEntry.previewPath));
      }
    }

    compiledTemplates.push(compiledEntry);
  }

  // Ensure authored source folders contain no undeclared stray files.
  for (const file of await listDirectFiles(path.join(srcDir, "templates"))) {
    assert(
      declaredTemplateFiles.has(file),
      `${label}: undeclared file in templates/: ${file}`,
    );
  }
  for (const file of await listDirectFiles(path.join(srcDir, "previews"))) {
    assert(
      declaredPreviewFiles.has(file),
      `${label}: undeclared file in previews/: ${file}`,
    );
  }

  const finalManifest = {
    schema_version: 1,
    kind: "diagram",
    template_id: rawSource.template_id,
    version: rawSource.version,
    title: rawSource.title,
    description: rawSource.description,
    category: rawSource.category,
    tags: rawSource.tags,
    locale: rawSource.locale ?? "en",
    locales: bundleLocales,
    ...(coverPath ? { preview_path: coverPath } : {}),
    checksum: "",
    diagram: {
      format,
      templates: compiledTemplates,
    },
  };

  const canonicalPayload = canonicalDiagramPayloadBytes(
    finalManifest,
    coverBytes,
  );
  finalManifest.checksum = sha256Hex(canonicalPayload);

  const manifestBytes = Buffer.from(
    `${JSON.stringify(finalManifest, null, 2)}\n`,
    "utf8",
  );
  zipEntries.push(["manifest.json", manifestBytes]);
  assert(
    zipEntries.length <= MAX_ZIP_ENTRIES,
    `${label}: archive entry count ${zipEntries.length} exceeds limit ${MAX_ZIP_ENTRIES}`,
  );

  const zipBytes = buildDeterministicZip(zipEntries);
  const outDir = path.join(DIAGRAMS_ROOT, finalManifest.template_id);
  const outPath = path.join(outDir, `${finalManifest.version}.zip`);

  if (checkMode) {
    let existing;
    try {
      existing = await readFile(outPath);
    } catch (error) {
      throw new Error(
        `${label}: missing packed archive ${path.relative(ROOT, outPath)} (${error.code ?? error.message})`,
      );
    }
    assert(
      existing.equals(zipBytes),
      `${label}: packed archive ${path.relative(ROOT, outPath)} drifted from authored sources; run 'node build/scripts/templates/pack-diagram-bundles.mjs'`,
    );
  } else {
    await mkdir(outDir, { recursive: true });
    await writeFile(outPath, zipBytes);
  }

  return {
    id: finalManifest.template_id,
    version: finalManifest.version,
    format,
    templateCount: compiledTemplates.length,
    checksum: finalManifest.checksum,
    zipSha256: sha256Hex(zipBytes),
    zipBytes: zipBytes.length,
    outPath: path.relative(ROOT, outPath),
  };
}

async function main() {
  const args = process.argv.slice(2);
  const checkMode = args.includes("--check");
  assert(
    args.every((arg) => arg === "--check"),
    `Unknown argument(s): ${args.filter((arg) => arg !== "--check").join(", ")}`,
  );

  const srcStat = await stat(SRC_ROOT).catch(() => null);
  assert(
    srcStat?.isDirectory(),
    `Missing diagram bundle source root: ${SRC_ROOT}`,
  );

  const dirs = (await readdir(SRC_ROOT, { withFileTypes: true }))
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .sort(compareCodeUnits);

  assert(
    dirs.length > 0,
    `No diagram bundle source directories under ${SRC_ROOT}`,
  );

  const results = [];
  for (const dir of dirs) {
    results.push(await packOneBundle(dir, checkMode));
  }

  const verb = checkMode ? "Verified" : "Packed";
  for (const res of results) {
    console.log(
      `${verb} ${res.id}@${res.version} (${res.format}, ${res.templateCount} templates, ${res.zipBytes} bytes, checksum=${res.checksum.slice(0, 12)}..., zipSha256=${res.zipSha256.slice(0, 12)}...) -> ${res.outPath}`,
    );
  }
}

await main();
