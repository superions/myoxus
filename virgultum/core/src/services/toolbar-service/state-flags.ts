// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { batch, signal } from "@preact/signals-core";

/** Bitmask encoding active toolbar channels and suppression gates. */
export enum ToolbarFlag {
  None = 0,
  Surface = 1,
  Block = 2,
  Text = 4,
  Native = 8,
  Hovering = 16,
  Hiding = 32,
  Accepting = 64,
}

const SUPPRESS_MASK = ToolbarFlag.Hiding | ToolbarFlag.Accepting;

/** Reactive bitmask state with monotonic revision bumps for same-mask refreshes. */
export class Flags {
  readonly value$ = signal<number>(ToolbarFlag.None);
  readonly revision$ = signal<number>(0);

  get value(): number {
    return this.value$.peek();
  }

  private mutateMask(transform: (bits: number) => number): void {
    this.value$.value = transform(this.value$.peek());
  }

  toggle(bit: ToolbarFlag, enabled: boolean): void {
    this.mutateMask((bits) => (enabled ? bits | bit : bits & ~bit));
  }

  check(bit: ToolbarFlag, bits = this.value): boolean {
    return (bits & bit) === bit;
  }

  contains(mask: number, bits = this.value): boolean {
    return (bits & mask) !== 0;
  }

  refresh(bit: ToolbarFlag): void {
    batch(() => {
      this.mutateMask((bits) => bits | bit);
      this.revision$.value = this.revision$.peek() + 1;
    });
  }

  hide(): void {
    this.mutateMask((bits) => bits | SUPPRESS_MASK);
  }

  show(): void {
    this.mutateMask((bits) => bits & ~SUPPRESS_MASK);
  }

  reset(): void {
    this.value$.value = ToolbarFlag.None;
  }

  readonly isSurface = () => this.check(ToolbarFlag.Surface);
  readonly isBlock = () => this.check(ToolbarFlag.Block);
  readonly isText = () => this.check(ToolbarFlag.Text);
  readonly isNative = () => this.check(ToolbarFlag.Native);
  readonly isHovering = () => this.check(ToolbarFlag.Hovering);
  readonly accept = () => this.check(ToolbarFlag.Accepting);
}
