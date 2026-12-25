// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import { ArrowUpBigIcon, StopIcon } from "@myoxus/icons/react";
import {
  Alert,
  getHotkeyHandler,
  Group,
  IconButton,
  Stack,
  Textarea,
} from "@myoxus/ui-facade";
import type {
  ClipboardEvent,
  KeyboardEvent,
  MouseEvent,
  ReactNode,
} from "react";
import { useMemo } from "react";

export interface ChatInputNotice {
  testId: string;
  message: string;
  color?: "myoxusWarning" | "myoxusError" | "myoxusInfo";
  onDismiss?: () => void;
}

export interface ChatInputViewProps {
  value: string;
  images: ReactNode;
  context: ReactNode;
  preferences: ReactNode;
  generating: boolean;
  /** Structured status notice (permission denied, model tools disabled, or full search outage). */
  searchNotice?: ChatInputNotice | null;
  /** Recoverable alert shown when a pasted/dropped image cannot be decoded or previewed. */
  imageNotice?: ChatInputNotice | null;
  imageInputUnsupported?: boolean;
  sendDisabled: boolean;
  onInput: (value: string) => void;
  onSend: (
    event:
      | MouseEvent<HTMLButtonElement>
      | KeyboardEvent<HTMLTextAreaElement>
      | globalThis.KeyboardEvent,
  ) => void;
  onStop: () => void;
  onPaste: (event: ClipboardEvent<HTMLTextAreaElement>) => void;
}

/** Pure controlled React composer view backed by `@myoxus/ui-facade`. */
export function ChatInputView(props: ChatInputViewProps) {
  const t = useI18n();
  const { onSend } = props;
  const handleKeyDown = useMemo(
    () =>
      getHotkeyHandler([
        [
          "Enter",
          (event) => {
            if (event.isComposing || event.keyCode === 229) return;
            onSend(event);
          },
          { preventDefault: false },
        ],
      ]),
    [onSend],
  );
  const actionLabel = props.generating
    ? t["com.myoxus.ai.chat-panel.stop"]()
    : t["com.myoxus.ai.chat-panel.send"]();
  return (
    <Stack gap="xs" data-myoxus-ui-role="chat-composer-input">
      {props.images}
      {props.searchNotice ? (
        <Alert
          color={props.searchNotice.color ?? "myoxusWarning"}
          role="status"
          data-testid={props.searchNotice.testId}
        >
          {props.searchNotice.message}
        </Alert>
      ) : null}
      {props.imageNotice ? (
        <Alert
          color={props.imageNotice.color ?? "myoxusWarning"}
          role="alert"
          withCloseButton={Boolean(props.imageNotice.onDismiss)}
          closeButtonLabel={
            props.imageNotice.onDismiss
              ? t["com.myoxus.common.dismiss"]()
              : undefined
          }
          onClose={props.imageNotice.onDismiss}
          data-testid={props.imageNotice.testId}
        >
          {props.imageNotice.message}
        </Alert>
      ) : null}
      {props.imageInputUnsupported ? (
        <Alert
          color="myoxusWarning"
          role="status"
          data-testid="chat-image-model-unsupported"
        >
          {t["com.myoxus.ai.chat-panel.image-model-unsupported"]()}
        </Alert>
      ) : null}
      <Textarea
        variant="unstyled"
        autosize
        minRows={2}
        maxRows={8}
        value={props.value}
        placeholder={t["com.myoxus.ai.chat-panel.input-placeholder"]()}
        aria-label={t["com.myoxus.ai.chat-panel.input-placeholder"]()}
        data-testid="chat-panel-input"
        onChange={props.onInput}
        onInput={(event) => props.onInput(event.currentTarget.value)}
        onKeyDown={handleKeyDown}
        onPaste={props.onPaste}
      />
      <Group justify="space-between" wrap="nowrap">
        {props.context}
        <Group wrap="nowrap">
          {props.preferences}
          <IconButton
            size="small"
            variant="primary"
            aria-label={actionLabel}
            tooltip={actionLabel}
            data-testid={
              props.generating ? "chat-panel-stop" : "chat-panel-send"
            }
            disabled={!props.generating && props.sendDisabled}
            onClick={props.generating ? props.onStop : props.onSend}
          >
            {props.generating ? <StopIcon /> : <ArrowUpBigIcon />}
          </IconButton>
        </Group>
      </Group>
    </Stack>
  );
}
