// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { FilterParams } from "@myoxus/core/modules/collection-rules";
import { WorkspacePropertyService } from "@myoxus/core/modules/workspace-property";
import { useI18n } from "@myoxus/i18n";
import { WarningIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  FilterChipSegment,
  type FilterChipTone,
  FilterChipTrigger,
  FilterChipValueSlot,
  Menu,
  MenuItem,
  type MenuProps,
  type MenuRef,
} from "@myoxus/ui-facade";
import {
  type ElementType,
  type ReactNode,
  type Ref,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { WorkspacePropertyIcon, WorkspacePropertyName } from "../properties";
import {
  isSupportedSystemPropertyType,
  SystemPropertyTypes,
} from "../system-property-types";
import {
  isSupportedWorkspacePropertyType,
  WorkspacePropertyTypes,
} from "../workspace-property-types";

export interface FilterValueEditorProps {
  filter: FilterParams;
  isDraft?: boolean;
  onDraftCompleted?: () => void;
  onChange?: (filter: FilterParams) => void;
}

export type FilterOptionsGroupChildren =
  | ReactNode
  | ((args: {
      isDraft?: boolean;
      onDraftCompleted?: () => void;
      menuRef: Ref<MenuRef>;
    }) => ReactNode);

/** Steps through draft-mode filter menus sequentially without overlapping popovers. */
export function FilterOptionsGroup({
  initialStep = 0,
  isDraft,
  items = [],
  onDraftCompleted,
}: {
  isDraft?: boolean;
  onDraftCompleted?: () => void;
  items?: FilterOptionsGroupChildren[];
  initialStep?: number;
}): ReactNode {
  const [step, setStep] = useState(initialStep);
  const menus = useRef<Record<number, MenuRef | null>>({});
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const onDraftCompletedRef = useRef(onDraftCompleted);
  onDraftCompletedRef.current = onDraftCompleted;
  const stepCount = useMemo(
    () => items.filter((entry) => typeof entry === "function").length,
    [items],
  );

  useEffect(() => {
    if (!isDraft) return;
    if (stepCount === 0 || step >= stepCount) {
      onDraftCompletedRef.current?.();
      return;
    }
    menus.current[step]?.changeOpen(true);
  }, [isDraft, step, stepCount]);

  useEffect(
    () => () => {
      if (timer.current !== null) clearTimeout(timer.current);
    },
    [],
  );

  const advance = useCallback(() => {
    if (!isDraft) return;
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = setTimeout(() => {
      timer.current = null;
      if (step + 1 < stepCount) setStep((prev) => prev + 1);
      else onDraftCompletedRef.current?.();
    }, 50);
  }, [isDraft, step, stepCount]);

  let current = 0;
  return items.map((entry) => {
    if (typeof entry !== "function") return entry;
    const index = current++;
    const childIsDraft = Boolean(isDraft) && step === index;
    return entry({
      isDraft: childIsDraft,
      onDraftCompleted: () => {
        if (childIsDraft) advance();
      },
      menuRef: (node: MenuRef | null) => {
        menus.current[index] = node;
        return () => {
          menus.current[index] = null;
        };
      },
    });
  });
}

/** Auto-opening filter value dropdown anchored on `FilterChipTrigger`. */
export function FilterValueMenu({
  children,
  contentOptions,
  isDraft,
  onDraftCompleted,
  rootOptions,
  ...menuProps
}: { isDraft?: boolean; onDraftCompleted?: () => void } & MenuProps) {
  const menuRef = useRef<MenuRef | null>(null);
  useEffect(() => {
    if (isDraft) menuRef.current?.changeOpen(true);
  }, [isDraft]);

  return (
    <Menu
      {...menuProps}
      ref={menuRef}
      contentOptions={contentOptions}
      rootOptions={{ onClose: onDraftCompleted, ...rootOptions }}
    >
      <FilterChipTrigger data-myoxus-ui-role="filter-chip-value-trigger">
        {children}
      </FilterChipTrigger>
    </Menu>
  );
}

export function UnknownFilterCondition({
  isDraft,
  onDraftCompleted,
}: {
  filter: FilterParams;
  isDraft?: boolean;
  onDraftCompleted?: () => void;
}) {
  const onDraftCompletedRef = useRef(onDraftCompleted);
  onDraftCompletedRef.current = onDraftCompleted;
  useEffect(() => {
    if (isDraft) onDraftCompletedRef.current?.();
  }, [isDraft]);

  return (
    <FilterChipSegment icon={<WarningIcon />} tone="danger">
      Unknown
    </FilterChipSegment>
  );
}

export function Condition({
  filter,
  icon,
  isDraft,
  methods = [],
  name,
  onChange,
  onDraftCompleted,
  tone = "primary",
  value: ValueEditor,
}: {
  filter: FilterParams;
  isDraft?: boolean;
  onDraftCompleted?: () => void;
  icon?: ReactNode;
  name: ReactNode;
  tone?: FilterChipTone;
  methods?: [string, ReactNode][];
  onChange?: (filter: FilterParams) => void;
  value?: ElementType<FilterValueEditorProps>;
}) {
  const matchedMethod = methods.find(([key]) => key === filter.method)?.[1];

  return (
    <>
      <FilterChipSegment icon={icon} tone={tone}>
        {name}
      </FilterChipSegment>
      <FilterOptionsGroup
        initialStep={methods.length > 1 ? 0 : 1}
        isDraft={isDraft}
        onDraftCompleted={onDraftCompleted}
        items={[
          methods.length > 0
            ? ({ menuRef, onDraftCompleted: finishMethod }) => (
                <Menu
                  key="method"
                  ref={menuRef}
                  rootOptions={{ onClose: finishMethod }}
                  items={methods.map(([methodKey, label]) => (
                    <MenuItem
                      key={methodKey}
                      selected={filter.method === methodKey}
                      onClick={() =>
                        onChange?.({ ...filter, method: methodKey })
                      }
                    >
                      {label}
                    </MenuItem>
                  ))}
                >
                  <FilterChipTrigger data-testid="filter-method">
                    {matchedMethod ?? "unknown"}
                  </FilterChipTrigger>
                </Menu>
              )
            : null,
          ValueEditor
            ? ({ isDraft: draftValue, onDraftCompleted: finishValue }) => (
                <FilterChipValueSlot key="value" data-testid="filter-value">
                  <ValueEditor
                    filter={filter}
                    isDraft={draftValue}
                    onChange={onChange}
                    onDraftCompleted={finishValue}
                  />
                </FilterChipValueSlot>
              )
            : null,
        ]}
      />
    </>
  );
}

function toMethodEntries(
  t: ReturnType<typeof useI18n>,
  methodMap?: Record<string, Parameters<ReturnType<typeof useI18n>["t"]>[0]>,
): [string, ReactNode][] {
  return Object.entries(methodMap ?? {}).map(([key, label]) => [
    key,
    t.t(label),
  ]);
}

export function PropertyFilterCondition(
  props: Required<Pick<FilterValueEditorProps, "filter" | "onChange">> &
    Pick<FilterValueEditorProps, "isDraft" | "onDraftCompleted">,
) {
  const t = useI18n();
  const propertyService = useService(WorkspacePropertyService);
  const info = useLiveData(propertyService.propertyInfo$(props.filter.key));

  if (!info || !isSupportedWorkspacePropertyType(info.type)) {
    return <UnknownFilterCondition {...props} />;
  }
  const spec = WorkspacePropertyTypes[info.type];
  if (!spec.filterMethod) {
    return <UnknownFilterCondition {...props} />;
  }
  return (
    <Condition
      {...props}
      icon={<WorkspacePropertyIcon propertyInfo={info} />}
      methods={toMethodEntries(t, spec.filterMethod)}
      name={<WorkspacePropertyName propertyInfo={info} />}
      value={spec.filterValue}
    />
  );
}

export function SystemFilterCondition(
  props: Required<Pick<FilterValueEditorProps, "filter" | "onChange">> &
    Pick<FilterValueEditorProps, "isDraft" | "onDraftCompleted">,
) {
  const t = useI18n();
  if (!isSupportedSystemPropertyType(props.filter.key)) {
    return <UnknownFilterCondition {...props} />;
  }
  const spec = SystemPropertyTypes[props.filter.key];
  if (!spec.filterMethod || !spec.filterValue) {
    return <UnknownFilterCondition {...props} />;
  }
  const Icon = spec.icon;
  return (
    <Condition
      {...props}
      icon={<Icon />}
      methods={toMethodEntries(t, spec.filterMethod)}
      name={t.t(spec.name)}
      value={spec.filterValue}
    />
  );
}
