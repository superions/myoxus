// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  isMyoxusLabelTone,
  myoxusTextStyles,
} from "@virgultum/core/styles/text";
import type { MyoxusTextAttributes } from "@virgultum/core/types";

/** Shared text ink for the editable Page and inert document-card excerpts. */
export function pageTextRun(
  doc: Document,
  insert: string,
  a: Record<string, unknown>,
): Node {
  let node: Node = doc.createTextNode(insert);
  for (const [mark, tag] of Object.entries({
    bold: "strong",
    italic: "em",
    underline: "u",
    strike: "s",
    superscript: "sup",
    subscript: "sub",
    code: "code",
  })) {
    if (a[mark]) {
      const el = doc.createElement(tag);
      // The global UI reset removes native document mark styling.
      if (mark === "italic") el.style.fontStyle = "italic";
      if (mark === "underline") el.style.textDecorationLine = "underline";
      if (mark === "strike") el.style.textDecorationLine = "line-through";
      if (mark === "superscript" || mark === "subscript") {
        el.dataset.myoxusScript = mark === "superscript" ? "super" : "sub";
        el.style.fontSize = "0.75em";
        el.style.lineHeight = "0";
        el.style.position = "relative";
        el.style.verticalAlign = "baseline";
        if (mark === "superscript") el.style.top = "-0.45em";
        else el.style.bottom = "-0.25em";
      }
      el.append(node);
      node = el;
    }
  }
  if (
    a.color ||
    a.background ||
    a.code ||
    a.fontSize ||
    a.fontFamily ||
    isMyoxusLabelTone(a.labelTone)
  ) {
    const el = doc.createElement("span");
    const styles = myoxusTextStyles(a as MyoxusTextAttributes);
    for (const [key, value] of Object.entries(styles)) {
      if (value != null) el.style.setProperty(key, String(value));
    }
    if (styles["--myoxus-adaptive-dark-fg"]) {
      el.dataset.adaptiveDarkFg = "true";
    }
    if (isMyoxusLabelTone(a.labelTone))
      el.dataset.myoxusLabelTone = a.labelTone;
    el.append(node);
    node = el;
  }
  return node;
}
