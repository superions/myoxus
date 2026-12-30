import { myoxusTextStyles } from "@virgultum/core/styles";
import type { MyoxusTextAttributes } from "@virgultum/core/types";
import { NativeViewElement } from "@virgultum/core/primitives/env";
import {
  inlineChild,
  setInlineStyles,
  ZERO_WIDTH_FOR_EMPTY_LINE,
} from "@virgultum/core/runtime/inline";
import type { DeltaInsert } from "@virgultum/core/store";

export class MyoxusText extends NativeViewElement {
  private value: DeltaInsert<MyoxusTextAttributes> = {
    insert: ZERO_WIDTH_FOR_EMPTY_LINE,
  };
  get delta() {
    return this.value;
  }
  set delta(value: DeltaInsert<MyoxusTextAttributes>) {
    this.value = value;
    if (this.isConnected) this.updateText();
  }
  connectedCallback() {
    this.updateText();
  }
  private updateText() {
    const { attributes, insert } = this.value;
    const tag = attributes?.code
      ? "code"
      : attributes?.superscript
        ? "sup"
        : attributes?.subscript
          ? "sub"
          : "span";
    const run = inlineChild(this, tag);
    const styles = attributes ? myoxusTextStyles(attributes) : {};
    setInlineStyles(run, styles);
    if (attributes?.superscript) {
      run.dataset.myoxusScript = "super";
      run.style.fontSize = "0.75em";
      run.style.lineHeight = "0";
      run.style.position = "relative";
      run.style.verticalAlign = "baseline";
      run.style.top = "-0.45em";
    } else if (attributes?.subscript) {
      run.dataset.myoxusScript = "sub";
      run.style.fontSize = "0.75em";
      run.style.lineHeight = "0";
      run.style.position = "relative";
      run.style.verticalAlign = "baseline";
      run.style.bottom = "-0.25em";
    } else {
      delete run.dataset.myoxusScript;
    }
    if (styles["--myoxus-adaptive-dark-fg"]) {
      run.dataset.adaptiveDarkFg = "true";
    } else {
      delete run.dataset.adaptiveDarkFg;
    }
    inlineChild(run, "v-text", { str: insert });
  }
}
