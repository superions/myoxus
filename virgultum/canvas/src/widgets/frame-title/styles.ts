export const frameTitleStyleVars = {
  nestedFrameOffset: 4,
  height: 22,
  fontSize: 14,
};

export const frameTitleStyle = `
  :host {
    position: absolute;
    display: flex;
    align-items: center;
    z-index: 3;
    border: 1px solid var(--myoxus-border-color);
    border-radius: 4px;
    width: fit-content;
    height: ${frameTitleStyleVars.height}px;
    padding: 0px 4px;
    transform-origin: left bottom;
    background-color: var(--bg-color);

    font-family: var(--myoxus-font-family);
    font-size: ${frameTitleStyleVars.fontSize}px;
    cursor: default;
    /* Only the title owns DOM click/edit handlers. Keep the surrounding frame
       pointer-transparent so it cannot intercept canvas controls or toolbars. */
    pointer-events: auto;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  :hover {
    background-color: color-mix(in srgb, var(--bg-color), #000000 7%);
  }

  ::highlight(myoxus-find-match) {
    background-color: var(--myoxus-text-highlight-yellow);
  }

  ::highlight(myoxus-find-active) {
    background-color: var(--myoxus-text-highlight-orange);
    color: var(--myoxus-text-primary-color);
  }

  :host([data-find-active-block="true"]) {
    outline: medium solid var(--myoxus-text-highlight-foreground-orange);
  }
`;
