import { css } from "@virgultum/core/styles";

export const tableContainer = css({
  display: "block",
  // Leave room for column/row options handles outside the top/left borders
  // and for the add-column / add-row controls outside the right/bottom borders.
  // Offset the left gutter with negative margin so the table's left border
  // aligns flush with surrounding prose paragraphs and headings.
  padding: "32px 36px 36px 32px",
  marginInlineStart: "-32px",
  width: "calc(100% + 32px)",
  overflowX: "auto",
  overflowY: "hidden",
  // Override the global `* { scrollbar-width: none }` reset in @myoxus/theme.
  // Keep `auto` in Chromium/Safari so `::-webkit-scrollbar` paints an always-
  // visible horizontal scrollbar when wide tables overflow (even on macOS with
  // overlay scrollbars), and fall back to `thin` in Firefox.
  scrollbarWidth: "auto",
  "-ms-overflow-style": "auto",
  "@supports not selector(::-webkit-scrollbar)": {
    scrollbarWidth: "thin",
    scrollbarColor: "var(--myoxus-black-30) transparent",
  },
  "::-webkit-scrollbar": {
    height: "8px",
  },
  "::-webkit-scrollbar-thumb:horizontal": {
    borderRadius: "4px",
    backgroundColor: "var(--myoxus-black-30)",
  },
  "::-webkit-scrollbar-track:horizontal": {
    backgroundColor: "transparent",
    height: "8px",
  },
  "&:hover::-webkit-scrollbar-thumb:horizontal": {
    borderRadius: "4px",
    backgroundColor: "var(--myoxus-text-secondary-color)",
  },
  "&:hover::-webkit-scrollbar-track:horizontal": {
    backgroundColor: "var(--myoxus-hover-color)",
    height: "8px",
  },
  "&[data-table-appearance='ruled'] table": {
    borderLeft: "0",
    borderRadius: "0",
  },
  "&[data-table-appearance='plain'] table": {
    border: "0",
  },
  "& thead th": {
    fontWeight: "600",
  },
  "& thead tr:last-child th": {
    borderBottom: "2px solid var(--myoxus-border-color)",
  },
  "& th[data-header-column='true']": {
    fontWeight: "600",
  },
  "&[data-table-striped='true'] tbody tr:nth-child(even) td:not([data-custom-bg='true'])":
    {
      backgroundColor:
        "color-mix(in srgb, var(--myoxus-background-secondary-color) 48%, transparent)",
    },
});

export const tableWrapper = css({
  overflow: "visible",
  borderCollapse: "separate",
  borderSpacing: "0",
  borderTop: "1px solid var(--myoxus-border-color)",
  borderLeft: "1px solid var(--myoxus-border-color)",
  borderRadius: "var(--mantine-radius-md)",
  position: "relative",
  width: "max-content",
});

export const table = css({});

export const rowStyle = css({});
