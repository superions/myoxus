// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { DocCustomPropertyInfo } from "@myoxus/core/modules/db";
import { useI18n } from "@myoxus/i18n";
import { RadioGroup, type RadioProps } from "@myoxus/ui-facade";

import {
  isSupportedWorkspacePropertyType,
  WorkspacePropertyTypes,
} from "../workspace-property-types";

export interface PropertyValueProps {
  propertyInfo?: DocCustomPropertyInfo;
  value: any;
  readonly?: boolean;
  onChange: (value: any, skipCommit?: boolean) => void;
}

/** Resolves a custom property's display label with localized type fallback. */
export function WorkspacePropertyName({
  propertyInfo,
}: {
  propertyInfo: DocCustomPropertyInfo;
}): string {
  const t = useI18n();
  if (propertyInfo.name) return propertyInfo.name;
  const spec = isSupportedWorkspacePropertyType(propertyInfo.type)
    ? WorkspacePropertyTypes[propertyInfo.type]
    : undefined;
  return spec?.name ? t.t(spec.name) : t["unnamed"]();
}

/** Block radio selector for workspace property values. */
export function PropertyRadioGroup({
  disabled,
  items,
  onChange,
  value,
}: Pick<RadioProps, "disabled" | "items" | "onChange" | "value" | "width">) {
  return (
    <RadioGroup
      block
      disabled={disabled}
      items={items}
      onChange={onChange}
      value={value}
    />
  );
}
