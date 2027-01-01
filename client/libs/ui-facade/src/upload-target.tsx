// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import {
  type ReactNode,
  type CSSProperties,
  useRef,
  useState,
  useCallback,
  forwardRef,
  type InputHTMLAttributes,
  type Ref,
} from "react";
import {
  Box,
  FileButton as MantineFileButton,
  Card as MantineCard,
  Center,
  Stack,
  ThemeIcon as MantineThemeIcon,
  Button as MantineButton,
} from "@mantine/core";
import { Dropzone as MantineDropzone } from "@mantine/dropzone";
import { reactNodeText } from "./helpers/accessibility";
import { UploadIcon } from "@myoxus/icons/react";
import { type MyoxusUiRoleProp } from "./helpers/ui-role";
import { renderSizedIconElement } from "./button";
import { MyoxusText } from "./typography";

export type UploadTargetProps = {
  title: ReactNode;
  description?: ReactNode;
  pickLabel: ReactNode;
  accept?: string;
  multiple?: boolean;
  directory?: boolean;
  disabled?: boolean;
  className?: string;
  style?: CSSProperties;
  "data-testid"?: string;
  "data-myoxus-ui-role"?: string;
  onFile?: (file: File) => void;
  onFiles?: (files: File[]) => void;
};

/**
 * Shared file and directory upload dropzone composed over Mantine `Dropzone`
 * (for files) and `FileButton` + `Card` (for `directory` uploads).
 *
 * Owns drag-state framing, keyboard activation (`Enter`/`Space`), and calm
 * `nav` / `body-small` typography so product modals never hand-roll dropzone
 * borders or spacing.
 */
export function UploadTarget({
  title,
  description,
  pickLabel,
  accept,
  multiple = false,
  directory = false,
  disabled = false,
  className,
  style,
  "data-testid": dataTestId,
  "data-myoxus-ui-role": uiRole,
  onFile,
  onFiles,
}: UploadTargetProps) {
  const resetFilePickerRef = useRef<() => void>(null);
  const dropzoneOpenRef = useRef<() => void>(null);
  const [drag, setDrag] = useState(false);

  const emitFiles = useCallback(
    (files: File[]) => {
      const firstFile = files[0];
      if (!firstFile) return;
      onFiles?.(files);
      onFile?.(firstFile);
    },
    [onFile, onFiles],
  );

  const handleDragOver = useCallback(
    (event: React.DragEvent<HTMLDivElement>) => {
      if (disabled) return;
      event.preventDefault();
      event.dataTransfer.dropEffect = "copy";
      setDrag(true);
    },
    [disabled],
  );

  const handleDragLeave = useCallback(() => {
    setDrag(false);
  }, []);

  const handleDropEvent = useCallback(
    (event: React.DragEvent<HTMLDivElement>) => {
      if (disabled) return;
      event.preventDefault();
      setDrag(false);
      const files = Array.from(event.dataTransfer.files ?? []);
      emitFiles(files);
    },
    [disabled, emitFiles],
  );

  const handleFilePick = useCallback(
    (payload: File | File[] | null) => {
      const files = Array.isArray(payload) ? payload : payload ? [payload] : [];
      emitFiles(files);
      resetFilePickerRef.current?.();
    },
    [emitFiles],
  );

  const renderSurfaceBody = (onOpen: () => void) => (
    <Stack align="center" gap="xs">
      <MantineThemeIcon
        aria-hidden
        color="myoxus"
        radius="xl"
        size="lg"
        variant="light"
      >
        <UploadIcon aria-hidden />
      </MantineThemeIcon>
      <MyoxusText component="span" typographySlot="nav">
        {title}
      </MyoxusText>
      {description ? (
        <MyoxusText
          component="span"
          maxWidth="46ch"
          tone="secondary"
          typographySlot="body-small"
        >
          {description}
        </MyoxusText>
      ) : null}
      <MantineButton
        type="button"
        disabled={disabled}
        mt="2xs"
        size="xs"
        variant="default"
        data-myoxus-ui-role="button:compact:upload-pick"
        onClick={(event) => {
          event.stopPropagation();
          onOpen();
        }}
      >
        {pickLabel}
      </MantineButton>
    </Stack>
  );

  if (!directory) {
    const open = () => {
      if (disabled) return;
      dropzoneOpenRef.current?.();
    };
    return (
      <MantineDropzone
        openRef={dropzoneOpenRef}
        disabled={disabled}
        multiple={multiple}
        activateOnClick={false}
        activateOnKeyboard={false}
        enablePointerEvents
        onDrop={(files) => {
          setDrag(false);
          emitFiles(files);
        }}
        onDragOverCapture={handleDragOver}
        onDragLeaveCapture={handleDragLeave}
        onDropCapture={(event) => {
          if (disabled) return;
          const files = Array.from(event.dataTransfer?.files ?? []);
          if (
            files.length > 0 &&
            !event.dataTransfer?.types?.includes("Files")
          ) {
            event.preventDefault();
            event.stopPropagation();
            setDrag(false);
            emitFiles(files);
          }
        }}
        inputProps={{
          accept,
          onChange: (event) => {
            event.stopPropagation();
            const files = Array.from(event.currentTarget.files ?? []);
            emitFiles(files);
            event.currentTarget.value = "";
          },
        }}
        // Dropzone contains the interactive pick button and hidden file input,
        // so `role="group"` preserves keyboard activation on the surface without
        // violating WCAG `nested-interactive`.
        role="group"
        tabIndex={disabled ? -1 : 0}
        aria-label={reactNodeText(title) || undefined}
        data-drag={drag ? "true" : "false"}
        data-disabled={disabled ? "true" : "false"}
        data-testid={dataTestId}
        data-myoxus-ui-role={uiRole ?? "button:upload-target"}
        className={className}
        p="xl"
        radius="lg"
        ta="center"
        bg={
          drag
            ? "var(--mantine-color-default-hover)"
            : "var(--mantine-color-body)"
        }
        bd={`calc(0.125rem * var(--mantine-scale)) dashed ${
          drag
            ? "var(--mantine-primary-color-filled)"
            : "var(--mantine-color-default-border)"
        }`}
        opacity={disabled ? 0.5 : 1}
        style={{
          ...style,
          cursor: disabled ? "not-allowed" : "pointer",
        }}
        onClick={open}
        onKeyDown={(event) => {
          // Ignore bubbled keys from the inner pick button so Enter/Space never double-triggers.
          if (event.target !== event.currentTarget) return;
          if (event.key === "Enter" || event.key === " ") {
            event.preventDefault();
            open();
          }
        }}
      >
        {renderSurfaceBody(open)}
      </MantineDropzone>
    );
  }

  // Directory upload is a browser-native extension. Mantine FileButton owns the
  // file input and reset behavior; the facade only passes webkitdirectory.
  return (
    <MantineFileButton
      accept={accept}
      multiple={multiple}
      disabled={disabled}
      resetRef={resetFilePickerRef}
      onChange={handleFilePick}
      inputProps={{ webkitdirectory: "" } as React.ComponentProps<"input">}
    >
      {({ onClick }) => {
        const open = () => {
          if (disabled) return;
          onClick();
        };

        return (
          <MantineCard
            // Dropzone contains the interactive pick button and hidden file input,
            // so `role="group"` preserves keyboard activation on the surface without
            // violating WCAG `nested-interactive`.
            role="group"
            tabIndex={disabled ? -1 : 0}
            aria-label={reactNodeText(title) || undefined}
            data-drag={drag ? "true" : "false"}
            data-disabled={disabled ? "true" : "false"}
            data-testid={dataTestId}
            data-myoxus-ui-role={uiRole ?? "button:upload-target"}
            className={className}
            p="xl"
            radius="lg"
            ta="center"
            bg={
              drag
                ? "var(--mantine-color-default-hover)"
                : "var(--mantine-color-body)"
            }
            bd={`calc(0.125rem * var(--mantine-scale)) dashed ${
              drag
                ? "var(--mantine-primary-color-filled)"
                : "var(--mantine-color-default-border)"
            }`}
            opacity={disabled ? 0.5 : 1}
            style={{
              ...style,
              cursor: disabled ? "not-allowed" : "pointer",
            }}
            onClick={open}
            onKeyDown={(event) => {
              if (event.target !== event.currentTarget) return;
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                open();
              }
            }}
            onDragOver={handleDragOver}
            onDragLeave={handleDragLeave}
            onDrop={handleDropEvent}
          >
            {renderSurfaceBody(open)}
          </MantineCard>
        );
      }}
    </MantineFileButton>
  );
}

export type FileDropOverlayProps = {
  visible: boolean;
  title: ReactNode;
  description?: ReactNode;
  icon?: ReactNode;
  "data-testid"?: string;
};

/**
 * Full-surface themed drop overlay shown while dragging OS files over a
 * workspace surface (for example an opened folder overview). Uses a sticky
 * viewport-bounded center frame (`100cqh` against `WorkbenchRouteSurface`) so
 * the drop card stays vertically centered even on long scrolled overviews, and
 * keeps `pointer-events: none` so nested targets never flicker `dragleave`.
 */
export function FileDropOverlay({
  visible,
  title,
  description,
  icon,
  "data-testid": dataTestId,
}: FileDropOverlayProps) {
  if (!visible) return null;
  return (
    <Box
      pos="absolute"
      inset={0}
      p="sm"
      data-testid={dataTestId}
      data-myoxus-ui-role="file-drop-overlay"
      style={{
        zIndex: "var(--myoxus-z-index-popover)",
        pointerEvents: "none",
      }}
    >
      <Center
        p="xl"
        style={{
          position: "sticky",
          top: "var(--mantine-spacing-sm)",
          height: "min(100%, calc(100cqh - 2 * var(--mantine-spacing-sm)))",
          borderRadius: "var(--mantine-radius-lg)",
          border:
            "calc(0.125rem * var(--mantine-scale)) dashed var(--mantine-primary-color-filled)",
          background:
            "color-mix(in srgb, var(--mantine-color-body) 72%, transparent)",
          backdropFilter: "blur(0.25rem)",
        }}
      >
        <MantineCard
          withBorder
          shadow="md"
          radius="lg"
          p="xl"
          ta="center"
          bg="var(--mantine-color-body)"
        >
          <Stack align="center" gap="xs">
            <MantineThemeIcon
              aria-hidden
              color="myoxus"
              radius="xl"
              size="xl"
              variant="light"
            >
              {renderSizedIconElement(icon ?? <UploadIcon aria-hidden />, {
                forceSize: true,
                size: "calc(var(--mantine-spacing-lg) + var(--mantine-spacing-2xs))",
              })}
            </MantineThemeIcon>
            <MyoxusText component="span" typographySlot="nav">
              {title}
            </MyoxusText>
            {description ? (
              <MyoxusText
                component="span"
                maxWidth="46ch"
                tone="secondary"
                typographySlot="body-small"
              >
                {description}
              </MyoxusText>
            ) : null}
          </Stack>
        </MantineCard>
      </Center>
    </Box>
  );
}

export const HiddenFileInput = forwardRef(function HiddenFileInput(
  {
    "data-myoxus-ui-role": uiRole = "hidden-file-input",
    style,
    ...props
  }: Omit<InputHTMLAttributes<HTMLInputElement>, "type"> & MyoxusUiRoleProp,
  ref: Ref<HTMLInputElement>,
) {
  // File inputs opened from menu actions should stay programmatically
  // triggerable without adding a second tabbable or screen-reader control.
  // Use a native input instead of Mantine Box so the HTML `hidden` attribute
  // cannot be lost through polymorphic component prop handling.
  return (
    <input
      {...props}
      ref={ref}
      type="file"
      hidden
      tabIndex={-1}
      aria-hidden="true"
      style={{
        height: 0,
        opacity: 0,
        overflow: "hidden",
        pointerEvents: "none",
        position: "fixed",
        width: 0,
        ...style,
      }}
      data-myoxus-ui-role={uiRole}
    />
  );
});
