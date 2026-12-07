// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { I18nString } from "@myoxus/i18n";
import { Entity, LiveData } from "@myoxus/infra";
import type { ComponentType, ReactNode } from "react";

export interface QuickSearchGroup {
  readonly id: string;
  readonly label: I18nString;
  readonly score?: number;
}

export type QuickSearchItemLabel =
  I18nString | { readonly title: I18nString; readonly subTitle?: I18nString };

type QuickSearchPayloadField<P> = [unknown] extends [P]
  ? { readonly payload?: P }
  : { readonly payload: P };

export type QuickSearchItem<S extends string = any, P = any> = {
  readonly id: string;
  readonly source: S;
  readonly group?: QuickSearchGroup;
  readonly label: QuickSearchItemLabel;
  readonly icon?: ReactNode | ComponentType;
  readonly score?: number;
  readonly timestamp?: number;
  readonly keyBinding?: string;
  readonly disabled?: boolean;
  readonly beforeSubmit?: () => boolean;
} & QuickSearchPayloadField<P>;

export interface QuickSearchSourceState {
  readonly group?: QuickSearchGroup;
  readonly loading: boolean;
  readonly error: unknown;
  readonly retry?: () => void;
}

export interface QuickSearchGroupSection {
  readonly group?: QuickSearchGroup;
  readonly items: readonly QuickSearchItem[];
  readonly state?: QuickSearchSourceState;
}

export interface QuickSearchOptions {
  readonly defaultQuery?: string;
  readonly placeholder?: I18nString;
  readonly label?: I18nString;
  readonly onOpenPage?: (query: string) => void;
}

export interface QuickSearchSession<S extends string = any, P = any> {
  readonly items$: LiveData<QuickSearchItem<S, P>[]>;
  readonly isLoading$?: LiveData<boolean>;
  readonly error$?: LiveData<any>;
  readonly group?: QuickSearchGroup;
  query(value: string): void;
  retry?: () => void;
  dispose?: () => void;
}

export type AnyQuickSearchSession = Omit<
  QuickSearchSession<any, any>,
  "items$"
> & {
  readonly items$: LiveData<any[]>;
};

export type QuickSearchSessionItem<T> = T extends {
  readonly items$: LiveData<(infer Item)[]>;
}
  ? Item
  : QuickSearchItem;

export type QuickSearchOpenTarget = "active" | "split" | "peek";

export type QuickSearchResultCallback<T = QuickSearchItem> = (
  result: T | null,
  openTarget?: QuickSearchOpenTarget,
) => void;

export abstract class QueryBackedQuickSearchSession<S extends string, P>
  extends Entity
  implements QuickSearchSession<S, P>
{
  protected readonly query$ = new LiveData("");
  abstract readonly items$: LiveData<QuickSearchItem<S, P>[]>;

  query(value: string) {
    this.query$.next(value);
  }
}
