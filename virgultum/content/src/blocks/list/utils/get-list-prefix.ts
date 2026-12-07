import {
  CheckBoxCheckSolidIcon,
  CheckBoxUnIcon,
  ToggleDownIcon,
  ToggleRightIcon,
} from "@myoxus/icons/native";
import type { ListBlockModel } from "@virgultum/core/models";
import { getNumberPrefix } from "@virgultum/core/utils";

export const BULLET_STYLE_GLYPHS: Readonly<Record<string, string>> = {
  disc: "•",
  circle: "○",
  square: "▪",
  "hollow-square": "▫",
  diamond: "❖",
  arrow: "▸",
  check: "✓",
  dash: "–",
};

const getListDepth = (model: ListBlockModel): number => {
  let depth = 0;
  let parent = model.store.getParent(model);
  while (parent?.flavour === model.flavour) {
    depth++;
    parent = model.store.getParent(parent);
  }
  return depth;
};

function getFirstRunTypography(model: ListBlockModel): {
  fontSize?: number;
  color?: string;
} {
  const delta = model.props.text.toDelta();
  const firstAttrs = delta.find(
    (op) => typeof op.insert === "string" && op.insert.length > 0,
  )?.attributes as { fontSize?: unknown; color?: unknown } | undefined;
  const fontSize =
    typeof firstAttrs?.fontSize === "number" &&
    Number.isFinite(firstAttrs.fontSize) &&
    firstAttrs.fontSize >= 6 &&
    firstAttrs.fontSize <= 200
      ? Math.round(firstAttrs.fontSize)
      : undefined;
  const color =
    typeof firstAttrs?.color === "string" && firstAttrs.color.trim().length > 0
      ? firstAttrs.color
      : undefined;
  return { fontSize, color };
}

export function updateListPrefix(
  prefix: HTMLElement,
  model: ListBlockModel,
  expanded: boolean,
) {
  const type = model.props.type$.value;
  const bulletStyle = model.props.bulletStyle$?.value;
  prefix.className = "myoxus-list-block__prefix";
  prefix.contentEditable = "false";
  prefix.style.fontSize = "";
  prefix.style.color = "";
  delete prefix.dataset.listDepth;
  delete prefix.dataset.bulletStyle;

  if (type === "bulleted") {
    const glyph = bulletStyle ? BULLET_STYLE_GLYPHS[bulletStyle] : undefined;
    if (glyph) {
      prefix.classList.add("myoxus-list-block__bulleted-custom");
      prefix.dataset.bulletStyle = bulletStyle;
      prefix.textContent = glyph;
      const runStyle = getFirstRunTypography(model);
      if (runStyle.fontSize) {
        prefix.style.fontSize = `${runStyle.fontSize}px`;
      }
      if (runStyle.color) {
        prefix.style.color = runStyle.color;
      }
    } else {
      prefix.classList.add("myoxus-list-block__bulleted");
      prefix.dataset.listDepth = String(getListDepth(model) % 3);
      prefix.replaceChildren();
    }
  } else if (type === "numbered") {
    prefix.classList.add("myoxus-list-block__numbered");
    if (bulletStyle) {
      prefix.dataset.bulletStyle = bulletStyle;
    }
    prefix.textContent = model.props.order$.value
      ? getNumberPrefix(
          model.props.order$.value,
          getListDepth(model),
          bulletStyle,
        )
      : getNumberPrefix(1, getListDepth(model), bulletStyle);
    if (bulletStyle) {
      const runStyle = getFirstRunTypography(model);
      if (runStyle.fontSize) {
        prefix.style.fontSize = `${runStyle.fontSize}px`;
      }
      if (runStyle.color) {
        prefix.style.color = runStyle.color;
      }
    }
  } else if (type === "todo" || type === "toggle") {
    const svg =
      type === "todo"
        ? model.props.checked$.value
          ? CheckBoxCheckSolidIcon
          : CheckBoxUnIcon
        : expanded
          ? ToggleDownIcon
          : ToggleRightIcon;
    if (type === "todo") {
      prefix.classList.add("myoxus-list-block__todo-prefix");
      prefix.classList.toggle("readonly", model.store.readonly);
    }
    // Only generated, package-owned SVG literals enter this node.
    prefix.innerHTML = svg;
  } else {
    prefix.replaceChildren();
    prefix.className = "";
  }
}
