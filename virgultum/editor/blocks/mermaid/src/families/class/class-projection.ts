// SPDX-License-Identifier: AGPL-3.0-or-later
import type { MermaidVisualNodeDetail } from "../runtime/gfx-model.js";
import {
  parseMermaidClassMember,
  type MermaidClassMember,
} from "../../engine/class/index.js";

/**
 * Formats Mermaid class member generic type delimiters (`~T~`, nested
 * `Map~K, List~V~~`) as angle brackets (`<T>`, `Map<K, List<V>>`) for display
 * while preserving a leading package-visibility `~` and leaving unbalanced
 * tildes untouched. Source roundtrip retains `detail.label` (`member.raw`).
 */
export function formatClassMemberDisplayText(raw: string): string {
  if (!raw.includes("~")) return raw;
  const leadingVisibility = /^(\s*~)/.exec(raw);
  const prefix = leadingVisibility ? leadingVisibility[1]! : "";
  const tail = raw.slice(prefix.length);
  if (!tail.includes("~")) return raw;
  let depth = 0;
  let formatted = "";
  for (let i = 0; i < tail.length; i += 1) {
    const ch = tail[i]!;
    if (ch !== "~") {
      formatted += ch;
      continue;
    }
    const prev = i > 0 ? tail[i - 1]! : "";
    const next = i + 1 < tail.length ? tail[i + 1]! : "";
    if (/[\w$]/.test(prev) && next !== "" && !/[\s,)\];~]/.test(next)) {
      formatted += "<";
      depth += 1;
    } else if (depth > 0) {
      formatted += ">";
      depth -= 1;
    } else {
      return raw;
    }
  }
  return depth === 0 ? prefix + formatted : raw;
}

export function createClassMemberDetails(
  ownerId: string,
  members: readonly (string | MermaidClassMember)[] | undefined,
  memberKeys: readonly string[] = [],
): MermaidVisualNodeDetail[] {
  return (members ?? [])
    .map((value, sourceIndex) => {
      const member =
        typeof value === "string"
          ? parseMermaidClassMember(value, {
              id: memberKeys[sourceIndex],
              classId: ownerId,
            })
          : value;
      return {
        id: member.id,
        kind:
          member.kind === "operation"
            ? ("operation" as const)
            : ("field" as const),
        label: member.raw,
        order: sourceIndex,
        sourceKey: member.id,
      };
    })
    .sort((left, right) => {
      if (left.kind === right.kind) return left.order - right.order;
      return left.kind === "field" ? -1 : 1;
    })
    .map((detail, order) => ({ ...detail, order }));
}
