// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import {
  type ColorInputProps as MantineColorInputProps,
  type TextareaProps,
  Textarea as MantineTextarea,
  type NumberInputProps,
  NumberInput as MantineNumberInput,
  Text,
  Fieldset as MantineFieldset,
  Group,
  Stack,
  Box,
  CloseButton,
  ColorInput as MantineColorInput,
  ColorPicker as MantineColorPicker,
  type ColorPickerProps as MantineColorPickerProps,
  PasswordInput as MantinePasswordInput,
  TextInput,
  type TextInputProps,
} from "@mantine/core";
import { SearchIcon } from "@myoxus/icons/react";
import {
  type CSSProperties,
  forwardRef,
  type ForwardedRef,
  type ComponentProps,
  type ReactNode,
  type FocusEvent,
  type KeyboardEventHandler,
  useCallback,
  useRef,
  useState,
} from "react";
import { cssVar } from "@myoxus/theme";
import { joinClassName } from "./helpers/class-name";
import { useModalPortalTarget } from "./helpers/modal-context";
import { type RoleBoxProps } from "./helpers/ui-role";
import { ErrorMessage } from "./feedback";
import { useNestedOverlayPortalProps } from "./popover";
import { useI18n } from "@myoxus/i18n";
import { resolveFacadeI18n } from "./helpers/accessibility";

export type MyoxusInputProps = Omit<
  TextInputProps,
  "onChange" | "onBlur" | "size"
> & {
  "data-myoxus-ui-role"?: string;
  [key: `data-${string}`]: unknown;
  onChange?: (value: string) => void;
  onBlur?: (ev: FocusEvent<HTMLInputElement>) => void;
  onEnter?: (value: string) => void;
  onKeyDown?: KeyboardEventHandler<HTMLInputElement>;
  inputStyle?: CSSProperties;
  inputClassName?: string;
  preFix?: ReactNode;
  endFix?: ReactNode;
  status?: "error" | "default";
  size?: "default" | "large" | "extraLarge";
  noBorder?: boolean;
  autoSelect?: boolean;
  mono?: boolean;
  block?: boolean;
};

export function createInputKeyDownHandler(
  onKeyDown: KeyboardEventHandler<HTMLInputElement> | undefined,
  onEnter: ((value: string) => void) | undefined,
): KeyboardEventHandler<HTMLInputElement> {
  return (event) => {
    onKeyDown?.(event);
    if (event.key === "Enter") {
      onEnter?.(event.currentTarget.value);
    }
  };
}

export const Input = forwardRef(function Input(
  {
    "data-myoxus-ui-role": uiRole,
    onChange,
    onEnter,
    onKeyDown,
    inputStyle,
    inputClassName,
    preFix,
    endFix,
    status = "default",
    size = "default",
    noBorder = false,
    autoSelect,
    mono = false,
    block = false,
    error,
    style,
    onFocus,
    ...props
  }: MyoxusInputProps,
  ref: ForwardedRef<HTMLInputElement>,
) {
  const handleKeyDown = createInputKeyDownHandler(onKeyDown, onEnter);
  return (
    <TextInput
      {...props}
      ref={ref}
      leftSection={preFix}
      rightSection={endFix}
      size={size === "extraLarge" ? "lg" : size === "large" ? "md" : "sm"}
      error={error ?? (status === "error" ? true : undefined)}
      style={{
        width: block ? "100%" : undefined,
        ...style,
      }}
      data-myoxus-ui-role={uiRole ?? "settings-input"}
      classNames={{
        input: inputClassName,
      }}
      onChange={(event) => onChange?.(event.currentTarget.value)}
      onKeyDown={handleKeyDown}
      onFocus={(event) => {
        if (autoSelect) event.currentTarget.select();
        onFocus?.(event);
      }}
      styles={{
        input: {
          width: block ? "100%" : undefined,
          ...(noBorder
            ? {
                background: "transparent",
                borderColor: "transparent",
                boxShadow: "none",
              }
            : null),
          fontFamily: mono ? "var(--mantine-font-family-monospace)" : undefined,
          ...inputStyle,
        },
      }}
    />
  );
});

export const RowInput = Input;
export type RowInputProps = MyoxusInputProps;
export const MyoxusTextInput = Input;

export type SearchInputProps = MyoxusInputProps & {
  clearable?: boolean;
  clearLabel?: string;
  onClear?: () => void;
};

function resolveSearchClearLabel(t?: ReturnType<typeof useI18n>): string {
  const fromHook = t?.["com.myoxus.database.view.clear-search"];
  if (typeof fromHook === "function") return fromHook();
  return "Clear search";
}

/**
 * Search field with leading search icon and localized clear CloseButton.
 * Supports controlled and uncontrolled values while keeping native TextInput sizing.
 */
export const SearchInput = forwardRef(function SearchInput(
  {
    "data-myoxus-ui-role": uiRole,
    type = "search",
    value,
    defaultValue,
    onChange,
    onClear,
    onEnter,
    onKeyDown,
    onFocus,
    inputStyle,
    inputClassName,
    preFix,
    endFix,
    leftSection,
    rightSection,
    rightSectionPointerEvents,
    clearable = true,
    clearLabel,
    status = "default",
    size = "default",
    noBorder = false,
    autoSelect,
    mono = false,
    block = false,
    disabled,
    readOnly,
    error,
    style,
    ...props
  }: SearchInputProps,
  ref: ForwardedRef<HTMLInputElement>,
) {
  const i18n = useI18n();
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [uncontrolledValue, setUncontrolledValue] = useState(() =>
    defaultValue == null ? "" : String(defaultValue),
  );
  const isControlled = value !== undefined;
  const currentValue = isControlled ? String(value ?? "") : uncontrolledValue;

  const setMergedRef = useCallback(
    (node: HTMLInputElement | null) => {
      inputRef.current = node;
      if (typeof ref === "function") {
        ref(node);
      } else if (ref) {
        ref.current = node;
      }
    },
    [ref],
  );

  const handleKeyDown = createInputKeyDownHandler(onKeyDown, onEnter);
  const handleClear = useCallback(() => {
    if (!isControlled) {
      setUncontrolledValue("");
      if (inputRef.current) {
        inputRef.current.value = "";
      }
    }
    onChange?.("");
    onClear?.();
    inputRef.current?.focus();
  }, [isControlled, onChange, onClear]);

  const showClearButton =
    clearable && !disabled && !readOnly && currentValue.length > 0;
  const resolvedClearLabel = clearLabel ?? resolveSearchClearLabel(i18n);
  const clearButton = showClearButton ? (
    <CloseButton
      size="sm"
      aria-label={resolvedClearLabel}
      onMouseDown={(event) => event.preventDefault()}
      onClick={handleClear}
    />
  ) : null;
  const customRightSection = endFix !== undefined ? endFix : rightSection;
  const resolvedRightSection =
    clearButton && customRightSection ? (
      <Group gap="2xs" wrap="nowrap" align="center">
        {clearButton}
        {customRightSection}
      </Group>
    ) : (
      (clearButton ?? customRightSection)
    );
  const resolvedLeftSection =
    preFix !== undefined ? (
      preFix
    ) : leftSection !== undefined ? (
      leftSection
    ) : (
      <SearchIcon aria-hidden="true" />
    );
  const hasBuiltInClear = clearButton !== null;

  return (
    <TextInput
      {...props}
      ref={setMergedRef}
      type={type}
      value={isControlled ? value : undefined}
      defaultValue={isControlled ? undefined : defaultValue}
      disabled={disabled}
      readOnly={readOnly}
      leftSection={resolvedLeftSection}
      rightSection={resolvedRightSection}
      rightSectionWidth={
        clearButton && customRightSection
          ? (props.rightSectionWidth ?? "auto")
          : props.rightSectionWidth
      }
      rightSectionPointerEvents={
        hasBuiltInClear
          ? (rightSectionPointerEvents ?? "auto")
          : rightSectionPointerEvents
      }
      size={size === "extraLarge" ? "lg" : size === "large" ? "md" : "sm"}
      error={error ?? (status === "error" ? true : undefined)}
      style={{
        width: block ? "100%" : undefined,
        ...style,
      }}
      data-myoxus-ui-role={uiRole ?? "search-input"}
      classNames={{
        input: inputClassName,
      }}
      onInput={(event) => {
        if (!isControlled) {
          setUncontrolledValue(event.currentTarget.value);
        }
        props.onInput?.(event);
      }}
      onChange={(event) => {
        const nextValue = event.currentTarget.value;
        if (!isControlled) {
          setUncontrolledValue(nextValue);
        }
        onChange?.(nextValue);
      }}
      onKeyDown={handleKeyDown}
      onFocus={(event) => {
        if (autoSelect) event.currentTarget.select();
        onFocus?.(event);
      }}
      styles={{
        input: {
          width: block ? "100%" : undefined,
          ...(noBorder
            ? {
                background: "transparent",
                borderColor: "transparent",
                boxShadow: "none",
              }
            : null),
          fontFamily: mono ? "var(--mantine-font-family-monospace)" : undefined,
          ...inputStyle,
        },
      }}
    />
  );
});

export type MyoxusPasswordInputProps = Omit<
  ComponentProps<typeof MantinePasswordInput>,
  "onChange" | "onBlur" | "size"
> & {
  onChange?: (value: string) => void;
  onEnter?: (value: string) => void;
  onKeyDown?: KeyboardEventHandler<HTMLInputElement>;
  inputStyle?: CSSProperties;
  preFix?: ReactNode;
  endFix?: ReactNode;
  status?: "error" | "default";
  size?: "default" | "large" | "extraLarge";
  noBorder?: boolean;
  autoSelect?: boolean;
  block?: boolean;
};

export const PasswordInput = forwardRef(function PasswordInput(
  {
    onChange,
    onEnter,
    onKeyDown,
    inputStyle,
    preFix,
    endFix,
    status = "default",
    size = "default",
    noBorder = false,
    autoSelect,
    block = false,
    onFocus,
    style,
    type: _type,
    visible,
    defaultVisible,
    onVisibilityChange,
    visibilityToggleButtonProps,
    error,
    ...props
  }: MyoxusPasswordInputProps,
  ref: ForwardedRef<HTMLInputElement>,
) {
  const i18n = useI18n();
  const [internalVisible, setInternalVisible] = useState(
    Boolean(defaultVisible),
  );
  const passwordVisible = visible ?? internalVisible;
  const resolvedError = error ?? (status === "error" ? true : undefined);
  const handleKeyDown = createInputKeyDownHandler(onKeyDown, onEnter);
  const handleVisibilityChange = (next: boolean) => {
    if (visible === undefined) {
      setInternalVisible(next);
    }
    onVisibilityChange?.(next);
  };
  return (
    <MantinePasswordInput
      {...props}
      ref={ref}
      leftSection={preFix}
      rightSection={endFix}
      size={size === "extraLarge" ? "lg" : size === "large" ? "md" : "sm"}
      error={resolvedError}
      aria-invalid={props["aria-invalid"] ?? (resolvedError ? true : undefined)}
      data-myoxus-ui-role="auth-password-input"
      visible={passwordVisible}
      onVisibilityChange={handleVisibilityChange}
      visibilityToggleButtonProps={{
        ...visibilityToggleButtonProps,
        "aria-label": passwordVisible
          ? i18n.t("common.hide")
          : i18n.t("common.show"),
      }}
      onChange={(event) => onChange?.(event.currentTarget.value)}
      onKeyDown={handleKeyDown}
      onFocus={(event) => {
        if (autoSelect) event.currentTarget.select();
        onFocus?.(event);
      }}
      style={{
        width: block ? "100%" : undefined,
        ...style,
      }}
      styles={{
        input: {
          width: block ? "100%" : undefined,
          ...(noBorder
            ? {
                background: "transparent",
                borderColor: "transparent",
                boxShadow: "none",
              }
            : null),
          ...inputStyle,
        },
      }}
    />
  );
});

export type PasswordInputProps = MyoxusPasswordInputProps;

/** Native picker for compact color triggers whose value belongs inside the popup. */
export const ColorPicker = forwardRef<HTMLDivElement, MantineColorPickerProps>(
  function ColorPicker(props, ref) {
    return (
      <MantineColorPicker
        {...props}
        ref={ref}
        data-myoxus-ui-role="color-picker"
      />
    );
  },
);

export type ColorInputProps = Omit<
  MyoxusInputProps,
  | "classNames"
  | "defaultValue"
  | "onChange"
  | "styles"
  | "type"
  | "value"
  | "vars"
> & {
  popoverProps?: MantineColorInputProps["popoverProps"];
  format?: MantineColorInputProps["format"];
  swatches?: MantineColorInputProps["swatches"];
  withPicker?: MantineColorInputProps["withPicker"];
  withEyeDropper?: MantineColorInputProps["withEyeDropper"];
  eyeDropperButtonProps?: MantineColorInputProps["eyeDropperButtonProps"];
  disallowInput?: MantineColorInputProps["disallowInput"];
  onChangeEnd?: MantineColorInputProps["onChangeEnd"];
  allowEmpty?: boolean;
  /** Source-backed fields may preserve native CSS values outside the picker format. */
  fixOnBlur?: boolean;
  defaultValue?: string;
  onChange?: (value: string) => void;
  value?: string;
};

export const ColorInput = forwardRef(function ColorInput(
  {
    allowEmpty = false,
    popoverProps,
    autoSelect,
    block = false,
    endFix,
    error,
    eyeDropperButtonProps,
    fixOnBlur,
    inputClassName,
    inputStyle,
    mono = false,
    noBorder = false,
    onChange,
    onEnter,
    onFocus,
    onKeyDown,
    preFix,
    size = "default",
    status = "default",
    style,
    ...props
  }: ColorInputProps,
  ref: ForwardedRef<HTMLInputElement>,
) {
  const i18n = useI18n();
  const handleKeyDown = createInputKeyDownHandler(onKeyDown, onEnter);
  const resolvedSize =
    size === "extraLarge" ? "lg" : size === "large" ? "md" : "sm";
  const [pickerOpened, setPickerOpened] = useState(false);
  const lastNonEmptyRef = useRef(
    (typeof props.value === "string" && props.value.trim()) ||
      (typeof props.defaultValue === "string" && props.defaultValue.trim()) ||
      "",
  );
  if (typeof props.value === "string" && props.value.trim().length > 0) {
    lastNonEmptyRef.current = props.value;
  }
  const modalTarget = useModalPortalTarget();
  const overlayPopoverLayer = useNestedOverlayPortalProps(popoverProps);
  const rootStyle = {
    width: block ? "100%" : undefined,
    ...style,
  };
  const sharedInputStyle = {
    ...(block ? { width: "100%" } : null),
    ...(noBorder
      ? {
          background: "transparent",
          borderColor: "transparent",
          boxShadow: "none",
        }
      : null),
    ...(mono ? { fontFamily: "var(--mantine-font-family-monospace)" } : null),
    ...inputStyle,
  };
  const handleFocus = (event: FocusEvent<HTMLInputElement>) => {
    if (autoSelect) event.currentTarget.select();
    onFocus?.(event);
  };
  const resolvedPickerOpened = popoverProps?.opened ?? pickerOpened;
  return (
    <MantineColorInput
      {...props}
      fixOnBlur={fixOnBlur}
      classNames={{ input: inputClassName }}
      data-mantine-stop-propagation={
        (modalTarget !== undefined && resolvedPickerOpened) || undefined
      }
      data-myoxus-ui-role="form-color-input"
      error={error ?? (status === "error" ? true : undefined)}
      eyeDropperButtonProps={{
        ...eyeDropperButtonProps,
        "aria-label":
          eyeDropperButtonProps?.["aria-label"] ??
          (eyeDropperButtonProps?.["aria-labelledby"]
            ? undefined
            : resolveFacadeI18n(i18n, "common.pick-color")),
      }}
      leftSection={preFix}
      onChange={(nextValue) => {
        if (nextValue.trim().length > 0) {
          lastNonEmptyRef.current = nextValue;
        }
        onChange?.(nextValue);
      }}
      onFocus={(event) => {
        setPickerOpened(!props.readOnly && !props.disabled);
        handleFocus(event);
      }}
      onBlur={(event) => {
        setPickerOpened(false);
        if (
          !allowEmpty &&
          event.currentTarget.value.trim().length === 0 &&
          lastNonEmptyRef.current.length > 0
        ) {
          onChange?.(lastNonEmptyRef.current);
        }
        props.onBlur?.(event);
      }}
      onClick={(event) => {
        setPickerOpened(!props.readOnly && !props.disabled);
        props.onClick?.(event);
      }}
      onKeyDown={(event) => {
        // Mantine keeps focus in the input, outside its picker dropdown.
        // Close that child first without dismissing an enclosing editor form.
        if (event.key === "Escape" && resolvedPickerOpened) {
          event.preventDefault();
          event.stopPropagation();
          setPickerOpened(false);
        } else handleKeyDown(event);
      }}
      popoverProps={{
        ...popoverProps,
        ...overlayPopoverLayer,
        opened: resolvedPickerOpened,
        onChange: (open) => {
          setPickerOpened(open);
          popoverProps?.onChange?.(open);
        },
      }}
      ref={ref}
      rightSection={endFix}
      size={resolvedSize}
      style={rootStyle}
      styles={{ input: sharedInputStyle }}
    />
  );
});

export type MyoxusTextareaProps = Omit<TextareaProps, "onChange"> & {
  onChange?: (value: string) => void;
  inputStyle?: CSSProperties;
  mono?: boolean;
  presentation?: "caption" | "cell";
};

// Authored captions keep their document placement, rather than form-control chrome.
const captionInputStyle: CSSProperties = {
  background: "transparent",
  border: 0,
  borderRadius: 0,
  padding: 0,
  minHeight: 0,
  textAlign: "center",
  color: cssVar("iconColor"),
  fontFamily: "inherit",
  fontSize: "var(--myoxus-font-sm)",
  lineHeight: "inherit",
};

// Inline grid/table cells inherit the host cell's exact surface, color, and
// typography so dark fills and selection outlines never flash white form chrome.
const cellInputStyle: CSSProperties = {
  border: 0,
  boxShadow: "none",
  borderRadius: 0,
  outline: "none",
  background: "transparent",
  color: "inherit",
  fontFamily: "inherit",
  fontSize: "inherit",
  fontWeight: "inherit",
  fontStyle: "inherit",
  lineHeight: "inherit",
  textAlign: "inherit",
  resize: "none",
  minHeight: 0,
  paddingBlock: "1px 2px",
  paddingInline: "0.375rem",
};

export const Textarea = forwardRef(function Textarea(
  {
    onChange,
    inputStyle,
    mono = false,
    presentation,
    variant,
    ...props
  }: MyoxusTextareaProps,
  ref: ForwardedRef<HTMLTextAreaElement>,
) {
  const isCell = presentation === "cell";
  const isCaption = presentation === "caption";
  const presentationStyle = isCaption
    ? captionInputStyle
    : isCell
      ? cellInputStyle
      : undefined;
  return (
    <MantineTextarea
      mt={isCaption ? "xs" : undefined}
      {...props}
      ref={ref}
      variant={variant ?? (isCell ? "unstyled" : undefined)}
      data-presentation={presentation}
      data-myoxus-ui-role={
        isCell
          ? "form-textarea:cell"
          : mono
            ? "form-textarea:mono"
            : "form-textarea"
      }
      onChange={(event) => onChange?.(event.currentTarget.value)}
      styles={{
        ...(isCell || isCaption
          ? {
              root: { width: "100%" },
              wrapper: { width: "100%" },
            }
          : undefined),
        input: {
          color: cssVar("textPrimaryColor"),
          ...presentationStyle,
          ...(mono
            ? { fontFamily: "var(--mantine-font-family-monospace)" }
            : undefined),
          ...inputStyle,
        },
      }}
    />
  );
});

export const MyoxusTextarea = Textarea;

export type MyoxusNumberInputProps = Omit<NumberInputProps, "onChange"> & {
  onChange?: (value: string | number) => void;
};

export const NumberInput = forwardRef(function NumberInput(
  { onChange, classNames, ...props }: MyoxusNumberInputProps,
  ref: ForwardedRef<HTMLInputElement>,
) {
  // Mantine NumberInput renders internal stepper buttons; classifying them here
  // keeps visual contracts from treating upstream controls as anonymous raw UI.
  const mergedClassNames =
    typeof classNames === "function"
      ? classNames
      : {
          ...classNames,
          control: joinClassName(
            "myoxus-ui-number-input-control",
            classNames?.control,
          ),
        };

  return (
    <MantineNumberInput
      {...props}
      ref={ref}
      data-myoxus-ui-role="form-number-input"
      classNames={mergedClassNames}
      onChange={(value) => onChange?.(value)}
    />
  );
});

export const MyoxusNumberInput = NumberInput;

export function FieldLabel({
  children,
  className,
  htmlFor,
  style,
  "data-testid": dataTestId,
}: RoleBoxProps & { htmlFor?: string }) {
  return (
    <Text
      component={htmlFor ? "label" : "span"}
      htmlFor={htmlFor}
      className={className}
      data-testid={dataTestId}
      style={{
        color: cssVar("textSecondaryColor"),
        ...style,
      }}
      data-myoxus-ui-role="form-field-label"
    >
      {children}
    </Text>
  );
}

export function FieldError({ children, className, style }: RoleBoxProps) {
  return (
    <ErrorMessage className={className} style={style}>
      {children}
    </ErrorMessage>
  );
}

/**
 * Native Mantine Fieldset for semantically disabling a complete form section.
 * Use `variant="unstyled"` when the fieldset owns behavior only and must not
 * introduce another bordered surface inside an existing Card or panel.
 */
export function FormFieldset(props: ComponentProps<typeof MantineFieldset>) {
  return <MantineFieldset {...props} />;
}

export function FormRow({
  label,
  labelFor,
  error,
  help,
  children,
  className,
  style,
  ...htmlProps
}: RoleBoxProps & {
  label?: ReactNode;
  labelFor?: string;
  error?: ReactNode;
  help?: ReactNode;
}) {
  return (
    <Stack
      {...htmlProps}
      className={className}
      gap={"var(--mantine-spacing-xs)"}
      style={style}
      data-myoxus-ui-role="form-row"
    >
      {label ? <FieldLabel htmlFor={labelFor}>{label}</FieldLabel> : null}
      {children}
      {help ? (
        <Text
          style={{
            color: cssVar("textSecondaryColor"),
          }}
          data-myoxus-ui-role="form-field-help"
        >
          {help}
        </Text>
      ) : null}
      {error ? <FieldError>{error}</FieldError> : null}
    </Stack>
  );
}

export function Label({
  children,
  className,
  style,
  htmlFor,
  leftSection,
  required = false,
  requiredLabel = "required",
  "data-testid": dataTestId,
  "data-myoxus-ui-role": uiRole,
}: RoleBoxProps & {
  htmlFor?: string;
  leftSection?: ReactNode;
  required?: boolean;
  requiredLabel?: string;
}) {
  return (
    <Box
      component="label"
      htmlFor={htmlFor}
      className={className}
      data-testid={dataTestId}
      style={{
        color: cssVar("textSecondaryColor"),
        ...style,
      }}
      data-myoxus-ui-role={uiRole ?? "form-field-label"}
    >
      {leftSection}
      {children}
      {required ? (
        <Box
          component="span"
          aria-label={requiredLabel}
          style={{
            marginInlineStart: "var(--mantine-spacing-2xs)",
            color: cssVar("errorColor"),
          }}
          data-myoxus-ui-role="form-field-required-mark"
        >
          *
        </Box>
      ) : null}
    </Box>
  );
}
