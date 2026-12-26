import { cssVar } from "@myoxus/theme";
import { editorBackgroundColors } from "@virgultum/core/services";
import { normalizeCalloutAppearance } from "@virgultum/core/models";
import type { CalloutBlockModel } from "@virgultum/core/models";

export const calloutBlockStyles = `
  myoxus-callout {
    display: block;
    margin-block: var(--mantine-spacing-sm);
  }

  myoxus-callout [data-callout-surface] {
    display: flex;
    align-items: flex-start;
    box-sizing: border-box;
    padding: var(--mantine-spacing-sm) var(--mantine-spacing-md);
    gap: var(--mantine-spacing-sm);
    border-radius: var(--mantine-radius-md);
  }

  myoxus-callout [data-callout-icon] {
    user-select: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: 0 0 auto;
    inline-size: 1.5rem;
    block-size: 1lh;
    line-height: 1;
    position: relative;
    background: color-mix(in srgb, var(--myoxus-text-primary-color) 7%, transparent);
    border-radius: var(--mantine-radius-sm);
  }

  :root:not([data-theme="dark"]):not([data-mantine-color-scheme="dark"])
    myoxus-callout
    [data-callout-icon] {
    filter: drop-shadow(0 0.5px 1px rgba(0, 0, 0, 0.22));
  }

  myoxus-callout
    [data-callout-surface][data-callout-titled="true"]
    [data-callout-icon] {
    block-size: 1.5rem;
  }

  myoxus-callout
    [data-callout-surface][data-callout-titled="true"]:has(
      [data-callout-title] button
    )
    [data-callout-icon] {
    block-size: 1.75rem;
  }

  myoxus-callout [data-callout-emoji] {
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  myoxus-callout
    [data-callout-surface]:not([data-callout-readonly="true"])
    [data-callout-emoji]:hover {
    cursor: pointer;
    opacity: 0.75;
  }

  myoxus-callout [data-callout-content] {
    flex: 1;
    min-width: 0;
  }

  myoxus-callout [data-callout-title] + [data-callout-body]:not([hidden]) {
    margin-block-start: var(--mantine-spacing-2xs);
  }

  myoxus-callout
    [data-callout-body]
    > .myoxus-block-children-container
    > :first-child {
    margin-block-start: 0;
  }

  myoxus-callout
    [data-callout-body]
    > .myoxus-block-children-container
    > :last-child {
    margin-block-end: 0;
  }
`;

export function calloutSurface(model: CalloutBlockModel) {
  const appearance =
    normalizeCalloutAppearance(model.props.appearance$.value) ?? "soft";
  const stored = model.props.backgroundColorName$.value;
  const name = !stored || stored === "default" ? "grey" : stored;
  const palette = editorBackgroundColors.find((color) => color.name === name);
  const emphasis =
    palette?.emphasis ?? cssVar(`--myoxus-text-highlight-foreground-${name}`);
  return {
    appearance,
    style: {
      backgroundColor:
        appearance === "soft"
          ? (palette?.background ??
            (name === "grey"
              ? cssVar("tagGray")
              : cssVar(`--myoxus-text-highlight-${name}`)))
          : cssVar(
              appearance === "accent"
                ? "backgroundSecondaryColor"
                : "backgroundPrimaryColor",
            ),
      color: appearance === "soft" ? (palette?.ink ?? "") : "",
      border: appearance === "outline" ? `1px solid ${emphasis}` : "",
      borderInlineStart: appearance === "accent" ? `3px solid ${emphasis}` : "",
    },
  };
}
