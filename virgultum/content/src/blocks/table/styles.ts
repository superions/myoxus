import { cssVar } from "@virgultum/core/theme";

export const tableBlockStyles = `
  myoxus-table [data-table-container] {
    display: block;
    /* Leave room for column/row options handles outside the top/left borders
       and for the add-column / add-row controls outside the right/bottom borders.
       Offset the left gutter with negative margin so the table's left border
       aligns flush with surrounding prose paragraphs and headings. */
    padding: 32px 36px 36px 32px;
    margin-inline-start: -32px;
    width: calc(100% + 32px);
    overflow-x: auto;
    overflow-y: hidden;
    /* Override the global scrollbar-width: none reset in @myoxus/theme.
       Keep auto in Chromium/Safari so ::-webkit-scrollbar paints an always-
       visible horizontal scrollbar when wide tables overflow (even on macOS with
       overlay scrollbars), and fall back to thin in Firefox. */
    scrollbar-width: auto;
    -ms-overflow-style: auto;
  }

  @supports not selector(::-webkit-scrollbar) {
    myoxus-table [data-table-container] {
      scrollbar-width: thin;
      scrollbar-color: var(--myoxus-black-30) transparent;
    }
  }

  myoxus-table [data-table-container]::-webkit-scrollbar {
    height: 8px;
  }

  myoxus-table [data-table-container]::-webkit-scrollbar-thumb:horizontal {
    border-radius: 4px;
    background-color: var(--myoxus-black-30);
  }

  myoxus-table [data-table-container]::-webkit-scrollbar-track:horizontal {
    background-color: transparent;
    height: 8px;
  }

  myoxus-table [data-table-container]:hover::-webkit-scrollbar-thumb:horizontal {
    border-radius: 4px;
    background-color: var(--myoxus-text-secondary-color);
  }

  myoxus-table [data-table-container]:hover::-webkit-scrollbar-track:horizontal {
    background-color: var(--myoxus-hover-color);
    height: 8px;
  }

  myoxus-table [data-table-wrapper] {
    overflow: visible;
    border-collapse: separate;
    border-spacing: 0;
    border-top: 1px solid var(--myoxus-border-color);
    border-left: 1px solid var(--myoxus-border-color);
    border-radius: var(--mantine-radius-md);
    position: relative;
    width: max-content;
  }

  myoxus-table [data-table-container][data-table-appearance="ruled"] table {
    border-left: 0;
    border-radius: 0;
  }

  myoxus-table [data-table-container][data-table-appearance="plain"] table {
    border: 0;
  }

  myoxus-table [data-table-container] thead th {
    font-weight: 600;
  }

  myoxus-table [data-table-container] thead tr:last-child th {
    border-bottom: 2px solid var(--myoxus-border-color);
  }

  myoxus-table [data-table-container] th[data-header-column="true"] {
    font-weight: 600;
  }

  myoxus-table
    [data-table-container][data-table-striped="true"]
    tbody
    tr:nth-child(even)
    td:not([data-custom-bg="true"]) {
    background-color: color-mix(
      in srgb,
      var(--myoxus-background-secondary-color) 48%,
      transparent
    );
  }

  myoxus-table [data-table-cell],
  myoxus-table-cell [data-table-cell] {
    position: relative;
    align-items: center;
    border-top: 0;
    border-left: 0;
    border-right: 1px solid;
    border-bottom: 1px solid;
    border-color: ${cssVar("borderColor")};
    isolation: auto;
    text-align: start;
    vertical-align: top;
  }

  /* Cell-border anchors sit outside the table perimeter so handles never slice
     across cell borders or overlap cell content; padding bridges the hover gap. */
  myoxus-table-cell [data-table-axis-control] {
    position: absolute;
    z-index: 2;
    opacity: 0;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  myoxus-table-cell [data-table-axis-control]:is(:hover, :focus-within) {
    opacity: 1;
  }

  myoxus-table-cell [data-table-axis-control="column"] {
    bottom: 100%;
    padding-bottom: 4px;
    left: 0;
    width: 100%;
  }

  myoxus-table-cell [data-table-axis-control="row"] {
    top: 0;
    right: 100%;
    padding-right: 4px;
    height: 100%;
    flex-direction: column;
  }

  myoxus-table-cell [data-table-indicator] {
    position: absolute;
    background-color: ${cssVar("primaryColor")};
    z-index: 2;
    transition: opacity 0.2s ease-in-out;
    pointer-events: none;
  }

  myoxus-table-cell [data-table-indicator="column-left"],
  myoxus-table-cell [data-table-indicator="column-right"] {
    top: -1px;
    height: calc(100% + 2px);
    width: 5px;
  }

  myoxus-table-cell [data-table-indicator="column-right"] {
    cursor: ew-resize;
    right: -3px;
    pointer-events: auto;
  }

  myoxus-table-cell [data-table-indicator="column-left"] {
    left: -2px;
  }

  myoxus-table-cell [data-table-indicator="row-top"],
  myoxus-table-cell [data-table-indicator="row-bottom"] {
    left: -1px;
    width: calc(100% + 2px);
    height: 5px;
  }

  myoxus-table-cell [data-table-indicator="row-bottom"] {
    bottom: -3px;
  }

  myoxus-table-cell [data-table-indicator="row-top"] {
    top: -2px;
  }

  /* Full table-edge hit areas support drag-to-grow/shrink and virtual count previews.
     Their coordinates remain with the table; native controls own visible chrome. */
  myoxus-table-add-button :is(.column-add, .row-add, .row-column-add) {
    display: flex;
    justify-content: center;
    align-items: center;
    position: absolute;
    opacity: 0;
  }

  myoxus-table-add-button
    :is(.column-add, .row-add, .row-column-add):is(
      :hover,
      :focus-within,
      .active
    ) {
    opacity: 1;
  }

  myoxus-table-add-button .column-add {
    cursor: col-resize;
    width: 16px;
    top: 0;
    left: calc(100% + 2px);
    height: 100%;
  }

  myoxus-table-add-button .row-add {
    cursor: row-resize;
    height: 16px;
    top: calc(100% + 2px);
    left: 0;
    width: 100%;
  }

  myoxus-table-add-button .row-column-add {
    cursor: nwse-resize;
    width: 16px;
    height: 16px;
    top: calc(100% + 2px);
    left: calc(100% + 2px);
  }
`;
