// SPDX-License-Identifier: AGPL-3.0-or-later

import { createOperationUuid } from "@myoxus/core/utils/uuid";

const BPMN_MODEL_NAMESPACE = "http://www.omg.org/spec/BPMN/20100524/MODEL";
const XML_NCNAME_START = /^[A-Za-z_]/;

/** BPMN 2.0 `xsd:IDREF` attributes (bare local IDs). */
const IDREF_ATTRIBUTES = new Set([
  "dataObjectRef",
  "inputDataRef",
  "outputDataRef",
]);

/** BPMN 2.0 reference attributes accepting bare IDs or local `tns:Id` QNames. */
const QNAME_ATTRIBUTES = new Set([
  "sourceRef",
  "targetRef",
  "attachedToRef",
  "activityRef",
  "default",
  "bpmnElement",
  "labelStyle",
  "processRef",
  "dataStoreRef",
  "itemSubjectRef",
  "messageRef",
  "errorRef",
  "escalationRef",
  "signalRef",
  "messageElement",
  "sourceElement",
  "targetElement",
  "choreographyActivityShape",
  "categoryValueRef",
  "operationRef",
  "calledElement",
  "calledChoreographyRef",
  "calledCollaborationRef",
  "definitionalCollaborationRef",
  "initiatingParticipantRef",
  "oneBehaviorEventRef",
  "noneBehaviorEventRef",
  "parameterRef",
  "evaluatesToTypeRef",
  "itemRef",
  "structureRef",
  "partitionElementRef",
  "participantRef",
  "innerParticipantRef",
  "outerParticipantRef",
  "innerMessageFlowRef",
  "outerMessageFlowRef",
  "innerConversationNodeRef",
  "outerConversationNodeRef",
  "correlationPropertyRef",
  "correlationKeyRef",
]);

/** BPMN 2.0 `xsd:IDREF` text elements (matched by local tag name). */
const IDREF_TEXT_ELEMENTS = new Set([
  "flowNodeRef",
  "sourceRef",
  "targetRef",
  "dataInputRefs",
  "dataOutputRefs",
  "optionalInputRefs",
  "optionalOutputRefs",
  "whileExecutingInputRefs",
  "whileExecutingOutputRefs",
  "inputSetRefs",
  "outputSetRefs",
  "dataInputRef",
  "dataOutputRef",
]);

/** BPMN 2.0 `xsd:QName` text elements (matched by local tag name). */
const QNAME_TEXT_ELEMENTS = new Set([
  "incoming",
  "outgoing",
  "loopDataInputRef",
  "loopDataOutputRef",
  "inMessageRef",
  "outMessageRef",
  "errorRef",
  "eventDefinitionRef",
  "resourceRef",
  "interfaceRef",
  "endPointRef",
  "operationRef",
  "correlationPropertyRef",
  "innerParticipantRef",
  "outerParticipantRef",
  "choreographyRef",
  "supports",
  "messageFlowRef",
  "participantRef",
  "categoryValueRef",
  "supportedInterfaceRef",
]);

/** Parent elements whose `<source>` / `<target>` children carry local BPMN QName refs. */
const SCOPED_QNAME_SOURCE_TARGET_PARENTS = new Set([
  "linkEventDefinition",
  "relationship",
]);

function resolveAttributeReferenceKind(
  elementLocalName: string,
  attrName: string,
): "idref" | "qname" | null {
  // Non-identity QNames name external XML types/implementations, not local BPMN IDs
  // (matches BPMN20__tItemDefinition/@structureRef and Interface/Operation/@implementationRef).
  if (
    (attrName === "structureRef" && elementLocalName === "itemDefinition") ||
    (attrName === "implementationRef" &&
      (elementLocalName === "interface" || elementLocalName === "operation"))
  ) {
    return null;
  }
  if (IDREF_ATTRIBUTES.has(attrName)) {
    return "idref";
  }
  if (
    QNAME_ATTRIBUTES.has(attrName) ||
    ((elementLocalName === "resourceParameter" ||
      elementLocalName === "correlationProperty") &&
      attrName === "type")
  ) {
    return "qname";
  }
  return null;
}

function resolveTextReferenceKind(
  currentLocalName: string,
  parentLocalName: string | undefined,
): "idref" | "qname" | null {
  if (IDREF_TEXT_ELEMENTS.has(currentLocalName)) {
    return "idref";
  }
  if (QNAME_TEXT_ELEMENTS.has(currentLocalName)) {
    return "qname";
  }
  if (
    (currentLocalName === "source" || currentLocalName === "target") &&
    parentLocalName !== undefined &&
    SCOPED_QNAME_SOURCE_TARGET_PARENTS.has(parentLocalName)
  ) {
    return "qname";
  }
  return null;
}

interface ParsedAttribute {
  name: string;
  value: string;
  valueStart: number;
  valueEnd: number;
}

interface ParsedOpenTag {
  endIndex: number;
  localName: string;
  selfClosing: boolean;
  attributes: ParsedAttribute[];
}

interface ElementFrame {
  localName: string;
  nsScope: ReadonlyMap<string, string>;
}

function localXmlName(qualifiedName: string): string {
  const colon = qualifiedName.indexOf(":");
  return colon === -1 ? qualifiedName : qualifiedName.slice(colon + 1);
}

function isXmlWhitespace(ch: string): boolean {
  return ch === " " || ch === "\t" || ch === "\n" || ch === "\r";
}

function parseOpenTag(xml: string, start: number): ParsedOpenTag | null {
  const len = xml.length;
  let i = start + 1;
  while (
    i < len &&
    !isXmlWhitespace(xml[i]!) &&
    xml[i] !== ">" &&
    xml[i] !== "/"
  ) {
    i++;
  }
  const qualifiedTagName = xml.slice(start + 1, i);
  if (!qualifiedTagName) return null;

  const attributes: ParsedAttribute[] = [];
  let selfClosing = false;

  while (i < len) {
    while (i < len && isXmlWhitespace(xml[i]!)) i++;
    if (i >= len) return null;
    if (xml[i] === ">") {
      return {
        endIndex: i + 1,
        localName: localXmlName(qualifiedTagName),
        selfClosing,
        attributes,
      };
    }
    if (xml[i] === "/" && xml[i + 1] === ">") {
      selfClosing = true;
      return {
        endIndex: i + 2,
        localName: localXmlName(qualifiedTagName),
        selfClosing,
        attributes,
      };
    }

    const nameStart = i;
    while (
      i < len &&
      !isXmlWhitespace(xml[i]!) &&
      xml[i] !== "=" &&
      xml[i] !== ">" &&
      xml[i] !== "/"
    ) {
      i++;
    }
    const name = xml.slice(nameStart, i);
    if (!name) return null;

    while (i < len && isXmlWhitespace(xml[i]!)) i++;
    if (xml[i] !== "=") {
      continue;
    }
    i++; // consume '='
    while (i < len && isXmlWhitespace(xml[i]!)) i++;
    const quote = xml[i];
    if (quote !== '"' && quote !== "'") {
      return null;
    }
    i++; // consume opening quote
    const valueStart = i;
    const valueEnd = xml.indexOf(quote, valueStart);
    if (valueEnd === -1) return null;
    attributes.push({
      name,
      value: xml.slice(valueStart, valueEnd),
      valueStart,
      valueEnd,
    });
    i = valueEnd + 1;
  }

  return null;
}

function skipSpecialConstruct(xml: string, start: number): number {
  if (xml.startsWith("<!--", start)) {
    const end = xml.indexOf("-->", start + 4);
    return end === -1 ? xml.length : end + 3;
  }
  if (xml.startsWith("<![CDATA[", start)) {
    const end = xml.indexOf("]]>", start + 9);
    return end === -1 ? xml.length : end + 3;
  }
  if (xml.startsWith("<?", start)) {
    const end = xml.indexOf("?>", start + 2);
    return end === -1 ? xml.length : end + 2;
  }
  if (xml.startsWith("<!", start)) {
    const end = xml.indexOf(">", start + 2);
    return end === -1 ? xml.length : end + 1;
  }
  return -1;
}

function sanitizeIdPrefix(originalId: string): string {
  const stripped = originalId.replace(/_[0-9a-f]{12,32}$/i, "");
  const cleaned = stripped.replace(/[^A-Za-z0-9._-]/g, "_").slice(0, 24);
  if (!cleaned || !XML_NCNAME_START.test(cleaned)) {
    return "Id";
  }
  return cleaned;
}

function generateUniqueBpmnId(originalId: string, taken: Set<string>): string {
  const prefix = sanitizeIdPrefix(originalId);
  let candidate: string;
  do {
    const suffix = createOperationUuid().replaceAll("-", "").slice(0, 16);
    candidate = `${prefix}_${suffix}`;
  } while (taken.has(candidate));
  taken.add(candidate);
  return candidate;
}

function extendNamespaceScope(
  parentScope: ReadonlyMap<string, string>,
  attributes: readonly ParsedAttribute[],
): ReadonlyMap<string, string> {
  let nextScope: Map<string, string> | null = null;
  for (const attr of attributes) {
    if (attr.name === "xmlns") {
      if (!nextScope) nextScope = new Map(parentScope);
      nextScope.set("", attr.value);
    } else if (attr.name.startsWith("xmlns:")) {
      if (!nextScope) nextScope = new Map(parentScope);
      nextScope.set(attr.name.slice(6), attr.value);
    }
  }
  return nextScope ?? parentScope;
}

function remapReferenceValue(
  rawValue: string,
  kind: "idref" | "qname",
  nsScope: ReadonlyMap<string, string>,
  targetNamespace: string | undefined,
  idMap: ReadonlyMap<string, string>,
): string {
  if (!rawValue) return rawValue;
  const colon = rawValue.indexOf(":");
  if (colon === -1) {
    const mapped = idMap.get(rawValue);
    if (!mapped) return rawValue;
    if (kind === "idref") return mapped;
    const defaultNs = nsScope.get("");
    const isLocalDefault =
      defaultNs === undefined ||
      defaultNs === "" ||
      defaultNs === BPMN_MODEL_NAMESPACE ||
      (targetNamespace !== undefined && defaultNs === targetNamespace);
    return isLocalDefault ? mapped : rawValue;
  }

  if (kind !== "qname") return rawValue;
  const prefix = rawValue.slice(0, colon);
  const localPart = rawValue.slice(colon + 1);
  const mapped = idMap.get(localPart);
  if (!mapped) return rawValue;
  const boundNs = nsScope.get(prefix);
  if (targetNamespace !== undefined && boundNs === targetNamespace) {
    return `${prefix}:${mapped}`;
  }
  return rawValue;
}

/**
 * Pure client-side BPMN 2.0 XML ID remapper.
 *
 * Collects every declared `id="..."` across the XML document, assigns each a
 * fresh valid XML NCName identifier, and rewrites all local BPMN 2.0 IDREF and
 * QName attribute/element references without touching text labels, comments,
 * CDATA sections, or foreign-namespace references.
 */
export function remapBpmnTemplateIds(xml: string): string {
  if (!xml) return xml;

  const declaredIds = new Set<string>();
  const len = xml.length;

  // Pass 1: collect all declared `id` attributes from real XML element tags.
  let pos = 0;
  while (pos < len) {
    const lt = xml.indexOf("<", pos);
    if (lt === -1) break;

    const specialEnd = skipSpecialConstruct(xml, lt);
    if (specialEnd !== -1) {
      pos = specialEnd;
      continue;
    }

    if (xml[lt + 1] === "/") {
      const gt = xml.indexOf(">", lt + 2);
      pos = gt === -1 ? len : gt + 1;
      continue;
    }

    const tag = parseOpenTag(xml, lt);
    if (!tag) {
      pos = lt + 1;
      continue;
    }

    for (const attr of tag.attributes) {
      if (attr.name === "id" && attr.value.length > 0) {
        declaredIds.add(attr.value);
      }
    }
    pos = tag.endIndex;
  }

  if (declaredIds.size === 0) {
    return xml;
  }

  const taken = new Set<string>(declaredIds);
  const idMap = new Map<string, string>();
  for (const originalId of declaredIds) {
    idMap.set(originalId, generateUniqueBpmnId(originalId, taken));
  }

  // Pass 2: rewrite declared IDs and all local BPMN 2.0 references in place.
  const chunks: string[] = [];
  const stack: ElementFrame[] = [];
  const rootEmptyScope: ReadonlyMap<string, string> = new Map();
  let targetNamespace: string | undefined;
  let cursor = 0;
  pos = 0;

  while (pos < len) {
    const lt = xml.indexOf("<", pos);
    const textEnd = lt === -1 ? len : lt;

    if (textEnd > pos && stack.length > 0) {
      const current = stack[stack.length - 1]!;
      const parent = stack.length >= 2 ? stack[stack.length - 2] : undefined;
      const textKind = resolveTextReferenceKind(
        current.localName,
        parent?.localName,
      );
      if (textKind) {
        const segment = xml.slice(pos, textEnd);
        const trimmed = segment.trim();
        if (trimmed.length > 0) {
          const mapped = remapReferenceValue(
            trimmed,
            textKind,
            current.nsScope,
            targetNamespace,
            idMap,
          );
          if (mapped !== trimmed) {
            const leadingEnd = segment.indexOf(trimmed);
            const trailingStart = leadingEnd + trimmed.length;
            chunks.push(
              xml.slice(cursor, pos),
              segment.slice(0, leadingEnd),
              mapped,
              segment.slice(trailingStart),
            );
            cursor = textEnd;
          }
        }
      }
    }

    if (lt === -1) break;

    const specialEnd = skipSpecialConstruct(xml, lt);
    if (specialEnd !== -1) {
      pos = specialEnd;
      continue;
    }

    if (xml[lt + 1] === "/") {
      const gt = xml.indexOf(">", lt + 2);
      if (gt === -1) break;
      const closingRaw = xml.slice(lt + 2, gt).trim();
      const closingLocal = localXmlName(closingRaw);
      for (let idx = stack.length - 1; idx >= 0; idx--) {
        if (stack[idx]!.localName === closingLocal) {
          stack.length = idx;
          break;
        }
      }
      pos = gt + 1;
      continue;
    }

    const tag = parseOpenTag(xml, lt);
    if (!tag) {
      pos = lt + 1;
      continue;
    }

    const parentScope =
      stack.length > 0 ? stack[stack.length - 1]!.nsScope : rootEmptyScope;
    const nsScope = extendNamespaceScope(parentScope, tag.attributes);

    if (tag.localName === "definitions" && targetNamespace === undefined) {
      const tnsAttr = tag.attributes.find(
        (attr) => attr.name === "targetNamespace",
      );
      if (tnsAttr) {
        targetNamespace = tnsAttr.value;
      }
    }

    for (const attr of tag.attributes) {
      let replacement: string | undefined;
      if (attr.name === "id") {
        replacement = idMap.get(attr.value);
      } else {
        const attrKind = resolveAttributeReferenceKind(
          tag.localName,
          attr.name,
        );
        if (attrKind) {
          replacement = remapReferenceValue(
            attr.value,
            attrKind,
            nsScope,
            targetNamespace,
            idMap,
          );
        }
      }

      if (replacement !== undefined && replacement !== attr.value) {
        chunks.push(xml.slice(cursor, attr.valueStart), replacement);
        cursor = attr.valueEnd;
      }
    }

    if (!tag.selfClosing) {
      stack.push({ localName: tag.localName, nsScope });
    }
    pos = tag.endIndex;
  }

  if (cursor < len) {
    chunks.push(xml.slice(cursor));
  }

  return chunks.join("");
}
