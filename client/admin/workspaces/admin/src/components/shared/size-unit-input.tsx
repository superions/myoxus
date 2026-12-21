// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * SizeUnitInput — a Mantine-via-Facade number input with an optional MB/GB unit
 * selector and error-state forwarding.
 */
import { FormSelect, Group, NumberInput } from "@myoxus/ui-facade";
import { useEffect, useRef, useState } from "react";

export interface SizeUnitInputProps {
  /** Current value in MB, or null when unset. */
  value: number | null;
  /** Called with the new integer value in MB whenever valid numeric input changes. */
  onChange: (mb: number) => void;
  /**
   * Called when raw input enters or leaves an empty or non-numeric draft
   * (e.g. `""` or `"-"`), allowing callers to show required validation and
   * block saving without overwriting the last numeric value.
   */
  onInvalidInputChange?: (invalid: boolean) => void;
  /** Visible field descriptor used as the programmatic label. */
  ariaLabel?: string;
  /** Programmatic label for the unit picker when GB switching is enabled. */
  unitAriaLabel?: string;
  /**
   * When true, renders a MB/GB dropdown next to the input.
   * Use for large storage values (e.g. max mirror storage).
   * When false (default), renders a plain "MB" label.
   */
  allowGb?: boolean;
  disabled?: boolean;
  /** Marks the numeric input invalid when bound or server validation fails. */
  error?: boolean;
}

type Unit = "MB" | "GB";

const MB_PER_GB = 1024;

/** Convert MB value to display value in the given unit. */
function toDisplay(mb: number | null, unit: Unit): string {
  if (mb === null) return "";
  if (unit === "GB") return String(mb / MB_PER_GB);
  return String(mb);
}

/**
 * Convert display string + unit to an integer MB value.
 * Returns NaN when empty, non-finite, or fractional in MB mode.
 */
function toMb(display: string, unit: Unit): number {
  const trimmed = display.trim();
  if (trimmed === "") return NaN;
  const n = Number(trimmed);
  if (!Number.isFinite(n)) return NaN;
  if (unit === "MB" && !Number.isInteger(n)) return NaN;
  const mb = unit === "GB" ? Math.round(n * MB_PER_GB) : n;
  return mb === 0 ? 0 : mb;
}

export function SizeUnitInput({
  value,
  onChange,
  onInvalidInputChange,
  ariaLabel,
  unitAriaLabel,
  allowGb = false,
  disabled = false,
  error,
}: SizeUnitInputProps) {
  const [{ unit, displayValue }, setInput] = useState(() => ({
    unit: "MB" as Unit,
    displayValue: toDisplay(value, "MB"),
  }));
  const onInvalidInputChangeRef = useRef(onInvalidInputChange);
  onInvalidInputChangeRef.current = onInvalidInputChange;
  const isFirstValueSyncRef = useRef(true);

  // Sync display when value prop changes from outside (e.g. async load or reset).
  // Preserve the currently selected unit and avoid clobbering an equivalent
  // rounded GB display string while the user is typing.
  useEffect(() => {
    if (isFirstValueSyncRef.current) {
      isFirstValueSyncRef.current = false;
      return;
    }
    setInput((current) => {
      if (
        value !== null &&
        toMb(current.displayValue, current.unit) === value
      ) {
        return current;
      }
      return {
        ...current,
        displayValue: toDisplay(value, current.unit),
      };
    });
    onInvalidInputChangeRef.current?.(false);
  }, [value]);

  useEffect(() => {
    return () => {
      onInvalidInputChangeRef.current?.(false);
    };
  }, []);

  const handleInputChange = (input: string | number) => {
    const raw = String(input);
    const prevMb = toMb(displayValue, unit);
    setInput((current) => ({ ...current, displayValue: raw }));
    if (raw.trim() === "") {
      onInvalidInputChangeRef.current?.(true);
      return;
    }
    const mb = toMb(raw, unit);
    if (!Number.isFinite(mb)) {
      onInvalidInputChangeRef.current?.(true);
      return;
    }
    onInvalidInputChangeRef.current?.(false);
    if (mb !== prevMb) {
      onChange(mb);
    }
  };

  const handleUnitChange = (nextUnit: Unit) => {
    // Re-derive display value in the new unit from the current integer MB value.
    const mb = toMb(displayValue, unit);
    const hasValidMb = Number.isFinite(mb);
    setInput({
      unit: nextUnit,
      displayValue: hasValidMb ? toDisplay(mb, nextUnit) : "",
    });
    if (!hasValidMb && displayValue.trim() !== "") {
      onInvalidInputChangeRef.current?.(true);
    }
  };

  // Mantine formats numbers in a text input; retain the numeric field's
  // accessible spinbutton contract while exposing the displayed unit's value.
  const ariaValueNow =
    displayValue !== "" && Number.isFinite(Number(displayValue))
      ? Number(displayValue)
      : undefined;

  if (!allowGb) {
    return (
      <NumberInput
        role="spinbutton"
        aria-valuenow={ariaValueNow}
        aria-label={ariaLabel}
        value={displayValue}
        disabled={disabled}
        error={error}
        allowDecimal={false}
        onChange={handleInputChange}
        suffix=" MB"
      />
    );
  }

  return (
    <Group grow wrap="nowrap">
      <NumberInput
        role="spinbutton"
        aria-valuenow={ariaValueNow}
        aria-label={ariaLabel}
        value={displayValue}
        disabled={disabled}
        error={error}
        allowDecimal={unit === "GB"}
        onChange={handleInputChange}
      />
      <FormSelect
        aria-label={unitAriaLabel}
        value={unit}
        allowDeselect={false}
        onChange={(value) => {
          if (value === "MB" || value === "GB") handleUnitChange(value);
        }}
        disabled={disabled}
        data={[
          { value: "MB", label: "MB" },
          { value: "GB", label: "GB" },
        ]}
      />
    </Group>
  );
}
