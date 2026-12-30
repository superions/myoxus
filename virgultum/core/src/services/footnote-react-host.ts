// SPDX-License-Identifier: AGPL-3.0-or-later
import { createIdentifier } from "../primitives/di/index";
import type { ExtensionType } from "../store/index";
import type { ReadonlySignal } from "@preact/signals-core";
import type { EndnoteNumberStyle, FootnotePlacement } from "../models/index";
export type FootnoteMarkerHostProps = {
  label?: string;
  hasPreview?: boolean;
  placement?: FootnotePlacement;
  number?: number;
  numberStyle?: EndnoteNumberStyle;
  missing: boolean;
  navigate: () => void;
};
export type FootnoteHeaderHostProps = {
  titleId: string;
  placement?: FootnotePlacement;
  number?: number;
  numberStyle?: EndnoteNumberStyle;
  readonly: boolean;
  canReturn: boolean;
  returnToMarker: () => void;
  remove: () => void;
  changePlacement: (placement: FootnotePlacement) => void;
  changeNumberStyle?: (style: EndnoteNumberStyle) => void;
};
export type FootnoteInsertionHostProps = {
  placement: FootnotePlacement;
  definitions: {
    id: string;
    placement?: FootnotePlacement;
    number?: number;
    numberStyle?: EndnoteNumberStyle;
    excerpt: string;
  }[];
  choose: (id?: string) => void;
  cancel: () => void;
};
export type FootnoteReactHost = {
  mountInsertion: (
    anchor: HTMLElement,
    props: FootnoteInsertionHostProps,
  ) => () => void;
  mountMarker: (
    anchor: HTMLElement,
    props: ReadonlySignal<FootnoteMarkerHostProps>,
  ) => () => void;
  mountHeader: (
    anchor: HTMLElement,
    props: ReadonlySignal<FootnoteHeaderHostProps>,
  ) => () => void;
};
export const FootnoteReactHostIdentifier =
  createIdentifier<FootnoteReactHost>("FootnoteReactHost");
export function FootnoteReactHostExtension(
  host: FootnoteReactHost,
): ExtensionType {
  return { setup: (di) => di.addImpl(FootnoteReactHostIdentifier, () => host) };
}
