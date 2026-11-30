// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useEnableAI } from "@myoxus/core/components/hooks/myoxus/use-enable-ai";
import {
  type AudioAttachmentBlock,
  transcriptTimestamp,
} from "@myoxus/core/modules/media/entities/audio-attachment-block";
import { TRANSCRIPTION_STATUS_CLAIMED } from "@myoxus/core/modules/media/entities/audio-transcription-job";
import { AudioAttachmentService } from "@myoxus/core/modules/media/services/audio-attachment";
import { AiJobStatus } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { TextIcon } from "@myoxus/icons/react";
import { LiveData, useLiveData, useService } from "@myoxus/infra";
import {
  AudioPlayer,
  Button,
  Group,
  MyoxusText,
  Stack,
  Tooltip,
} from "@myoxus/ui-facade";
import { formatByteSize } from "@virgultum/core/primitives/utils";
import type { AttachmentBlockModel } from "@virgultum/editor/model";
import { useEffect, useMemo, useRef, useState } from "react";

import type { AttachmentEmbedPreviewProps } from "../contracts";
import { TranscriptionBlock } from "./transcription-view";

const SEEK_EPSILON_SECONDS = 0.02;

function computeLiveSeekTime(
  state: string,
  seekOffset: number,
  updateTime: number,
  playbackRate: number,
  duration: number,
): number {
  const maxDuration = duration > 0 ? duration : Number.MAX_SAFE_INTEGER;
  if (state !== "playing") {
    return Math.min(maxDuration, Math.max(0, seekOffset));
  }
  const elapsedSeconds =
    ((Date.now() - updateTime) / 1000) * (playbackRate || 1);
  const raw = seekOffset + elapsedSeconds;
  if (duration > 0 && Math.abs(raw - duration) < SEEK_EPSILON_SECONDS) {
    return duration;
  }
  return Math.min(maxDuration, Math.max(0, raw));
}

function useSmoothSeekTime(
  playback:
    | {
        readonly state: string;
        readonly seekOffset: number;
        readonly updateTime: number;
        readonly playbackRate: number;
      }
    | null
    | undefined,
  duration: number,
): number {
  const [seekTime, setSeekTime] = useState(0);

  useEffect(() => {
    if (!playback) {
      setSeekTime(0);
      return;
    }

    const sync = () => {
      const next = computeLiveSeekTime(
        playback.state,
        playback.seekOffset,
        playback.updateTime,
        playback.playbackRate,
        duration,
      );
      setSeekTime((current) =>
        Math.abs(current - next) < SEEK_EPSILON_SECONDS ? current : next,
      );
    };

    sync();
    if (playback.state !== "playing") return;

    let frameId = 0;
    const tick = () => {
      sync();
      frameId = window.requestAnimationFrame(tick);
    };
    frameId = window.requestAnimationFrame(tick);
    return () => {
      window.cancelAnimationFrame(frameId);
    };
  }, [duration, playback]);

  return seekTime;
}

/**
 * Optional generative AI enrichment controls (summary & action items) isolated
 * from speech transcription so transcription works even when Copilot AI is off.
 */
function EnrichmentActions({
  block,
  busy,
  onAction,
}: {
  readonly block: AudioAttachmentBlock;
  readonly busy: boolean;
  readonly onAction: (button: HTMLButtonElement) => void;
}) {
  const enableAI = useEnableAI();
  const [requested, setRequested] = useState<"summary" | "actions" | null>(
    null,
  );
  const t = useI18n();

  if (!enableAI) {
    return (
      <MyoxusText>{t["com.myoxus.audio.enrichment.unavailable"]()}</MyoxusText>
    );
  }

  return (
    <Group
      onKeyDown={(event) => event.stopPropagation()}
      onClick={(event) => event.stopPropagation()}
    >
      <Button
        disabled={busy}
        loading={busy && requested === "summary"}
        onClick={(event) => {
          setRequested("summary");
          onAction(event.currentTarget);
          void block.transcriptionJob.enrich({ summary: true, actions: false });
        }}
      >
        {t["com.myoxus.audio.enrichment.generate-summary"]()}
      </Button>
      <Button
        disabled={busy}
        loading={busy && requested === "actions"}
        onClick={(event) => {
          setRequested("actions");
          onAction(event.currentTarget);
          void block.transcriptionJob.enrich({ summary: false, actions: true });
        }}
      >
        {t["com.myoxus.audio.enrichment.generate-actions"]()}
      </Button>
    </Group>
  );
}

function AttachmentAudioPlayer({
  block,
}: {
  readonly block: AudioAttachmentBlock;
}) {
  const t = useI18n();
  const media = block.audioMedia;
  const playback = useLiveData(media.playbackState$);
  const stats = useLiveData(media.stats$);
  const expanded = useLiveData(block.expanded$);
  const readonly$ = useMemo(
    () =>
      block.props.store?.readonly$
        ? LiveData.fromSignal(block.props.store.readonly$)
        : null,
    [block],
  );
  const liveReadonly = useLiveData(readonly$);
  const readonly = liveReadonly ?? Boolean(block.props.store?.readonly);
  const inserted = useLiveData(block.hasTranscription$);
  const result = useLiveData(block.transcriptionJob.result$);
  const status = useLiveData(block.transcriptionJob.status$).status;
  const ready = status === TRANSCRIPTION_STATUS_CLAIMED;
  const enrichment = useLiveData(block.transcriptionJob.enrichment$);
  const enriching = useLiveData(block.transcriptionJob.enrichmentBusy$);
  const enrichmentError = useLiveData(block.transcriptionJob.enrichmentError$);
  const capability = useLiveData(block.transcriptionJob.capability$);
  const busy = useLiveData(block.transcriptionJob.transcribing$);
  const error = useLiveData(block.transcriptionJob.error$);
  const loadingError = useLiveData(media.loadError$);

  const actionRef = useRef<HTMLButtonElement>(null);
  const returnActionFocus = useRef(false);
  const focusTarget = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    const button = focusTarget.current ?? actionRef.current;
    if (!button) return;
    const ownerDoc = button.ownerDocument;
    if (!busy && !enriching) {
      // Return focus displaced to document.body when loading disables a button,
      // without scrolling the player or stealing focus from another interaction.
      if (
        returnActionFocus.current &&
        ownerDoc.activeElement === ownerDoc.body &&
        !button.disabled &&
        button.isConnected
      ) {
        button.focus({ preventScroll: true });
      }
      returnActionFocus.current = false;
      return;
    }

    const handleMoved = (event: Event) => {
      if (
        (event.type === "pointerdown" || event.target !== ownerDoc.body) &&
        !button.contains(event.target as Node)
      ) {
        returnActionFocus.current = false;
      }
    };
    const handleNavigated = (event: KeyboardEvent) => {
      if (event.key === "Tab" || event.key === "Escape") {
        returnActionFocus.current = false;
      }
    };

    ownerDoc.addEventListener("focusin", handleMoved);
    ownerDoc.addEventListener("pointerdown", handleMoved);
    ownerDoc.addEventListener("keydown", handleNavigated);
    return () => {
      ownerDoc.removeEventListener("focusin", handleMoved);
      ownerDoc.removeEventListener("pointerdown", handleMoved);
      ownerDoc.removeEventListener("keydown", handleNavigated);
    };
  }, [busy, enriching]);

  const duration = stats?.duration ?? 0;
  const seekTime = useSmoothSeekTime(playback, duration);

  const unavailable = capability
    ? !capability.allowed
      ? t["com.myoxus.audio.transcription.denied"]()
      : !capability.enabled
        ? t["com.myoxus.audio.transcription.disabled"]()
        : !capability.configured
          ? t["com.myoxus.audio.transcription.unconfigured"]()
          : null
    : null;

  const statusText =
    status === AiJobStatus.Pending
      ? t["com.myoxus.audio.transcription.queued"]()
      : status === AiJobStatus.Running || status === "started"
        ? t["com.myoxus.audio.transcription.processing"]()
        : ready
          ? t["com.myoxus.audio.transcription.complete"]()
          : status === "paused"
            ? t["com.myoxus.audio.transcription.paused"]()
            : unavailable;

  const previewLabel = expanded
    ? t["com.myoxus.audio.transcription.hide"]()
    : t["com.myoxus.audio.transcription.show"]();

  const actionLabel = ready
    ? previewLabel
    : status === "paused"
      ? t["com.myoxus.audio.transcription.resume"]()
      : status === AiJobStatus.Failed
        ? t["Retry"]()
        : t["com.myoxus.audio.transcription.transcribe"]();

  const tooltipContent =
    ready || status === "paused"
      ? actionLabel
      : (unavailable ??
        (capability
          ? t["com.myoxus.audio.transcription.limits"]({
              size:
                formatByteSize(capability.maxInputBytes) ??
                String(capability.maxInputBytes),
              seconds: new Intl.NumberFormat(t.language).format(
                capability.maxDurationSeconds,
              ),
            })
          : t["com.myoxus.audio.transcription.processing"]()));

  const sizeLabel = formatByteSize(block.props.props.size);

  return (
    <Stack>
      <AudioPlayer
        name={block.props.props.name || "audio"}
        description={
          <Stack>
            {sizeLabel ? <MyoxusText>{sizeLabel}</MyoxusText> : null}
            {loadingError ? (
              <Group>
                <MyoxusText tone="danger">{loadingError.message}</MyoxusText>
                <Button onClick={() => media.revalidateBuffer()}>
                  {t["com.myoxus.editor.toolbar.reload"]()}
                </Button>
              </Group>
            ) : null}
            {statusText ? (
              <MyoxusText role="status">{statusText}</MyoxusText>
            ) : null}
            {error ? (
              <MyoxusText tone="danger" role="alert">
                {error.message}
              </MyoxusText>
            ) : null}
          </Stack>
        }
        loading={duration === 0}
        playbackState={playback?.state || "idle"}
        waveform={stats?.waveform ?? []}
        seekTime={seekTime}
        duration={duration}
        onClick={(event) => event.stopPropagation()}
        onPlay={() => media.play()}
        onPause={() => media.pause()}
        onStop={() => media.stop()}
        onSeek={(time) => media.seekTo(time)}
        playbackRate={playback?.playbackRate || 1}
        onPlaybackRateChange={(rate) => media.setPlaybackRate(rate)}
        notesEntry={
          <Group>
            {(result || inserted) && !ready ? (
              <Button
                prefix={<TextIcon />}
                onClick={() => block.expanded$.setValue(!expanded)}
              >
                {previewLabel}
              </Button>
            ) : null}
            <Tooltip content={tooltipContent}>
              <Button
                ref={actionRef}
                disabled={
                  !ready &&
                  status !== "paused" &&
                  (busy || Boolean(unavailable) || !capability)
                }
                loading={busy}
                prefix={<TextIcon />}
                onClick={(event) => {
                  if (ready) {
                    block.expanded$.setValue(!expanded);
                    return;
                  }
                  focusTarget.current = event.currentTarget;
                  returnActionFocus.current =
                    event.currentTarget.ownerDocument.activeElement ===
                    event.currentTarget;
                  if (status === "paused") {
                    void block.transcriptionJob.restore();
                  } else {
                    void block.transcribe();
                  }
                }}
              >
                {actionLabel}
              </Button>
            </Tooltip>
            {result && !inserted && !readonly ? (
              <Button
                onClick={() =>
                  block.insertTranscript(
                    t["com.myoxus.audio.transcription.title"](),
                  )
                }
              >
                {t["com.myoxus.audio.transcription.insert"]()}
              </Button>
            ) : null}
          </Group>
        }
      />

      {expanded && !inserted && result ? (
        <Stack data-myoxus-ui-role="attachment-audio-preview">
          <MyoxusText>{t["com.myoxus.audio.transcription.title"]()}</MyoxusText>
          {result.segments.length ? (
            result.segments.map((segment, index) => (
              <MyoxusText key={index}>
                {segment.startSeconds !== undefined
                  ? `${transcriptTimestamp(segment.startSeconds)} `
                  : ""}
                {segment.speaker ? `${segment.speaker} ` : ""}
                {segment.text}
              </MyoxusText>
            ))
          ) : (
            <MyoxusText>{result.text}</MyoxusText>
          )}
        </Stack>
      ) : null}

      {ready ? (
        <Stack data-myoxus-ui-role="attachment-audio-enrichment">
          <MyoxusText>
            {t["com.myoxus.audio.enrichment.description"]()}
          </MyoxusText>
          {capability?.copilot ? (
            <EnrichmentActions
              block={block}
              busy={enriching}
              onAction={(button) => {
                focusTarget.current = button;
                returnActionFocus.current =
                  button.ownerDocument.activeElement === button;
              }}
            />
          ) : (
            <MyoxusText>
              {t["com.myoxus.audio.enrichment.unavailable"]()}
            </MyoxusText>
          )}
          {enrichmentError || enrichment?.status === AiJobStatus.Failed ? (
            <MyoxusText tone="danger" role="alert">
              {t["com.myoxus.audio.enrichment.failed"]()}
            </MyoxusText>
          ) : null}
          {enrichment?.summary ? (
            <Stack>
              <MyoxusText>{t["com.myoxus.common.summary"]()}</MyoxusText>
              {enrichment.summary
                .split("\n")
                .filter(Boolean)
                .map((line, index) => (
                  <MyoxusText key={index}>{line}</MyoxusText>
                ))}
            </Stack>
          ) : null}
          {enrichment?.actions ? (
            <Stack>
              <MyoxusText>
                {t["com.myoxus.journal.template.section.action-items"]()}
              </MyoxusText>
              {enrichment.actions
                .split("\n")
                .filter(Boolean)
                .map((line, index) => (
                  <MyoxusText key={index}>{line}</MyoxusText>
                ))}
            </Stack>
          ) : null}
        </Stack>
      ) : null}
    </Stack>
  );
}

function useAttachmentMediaBlock(
  model: AttachmentBlockModel,
): AudioAttachmentBlock | null {
  const audioService = useService(AudioAttachmentService);
  const [block, setBlock] = useState<AudioAttachmentBlock | null>(null);

  useEffect(() => {
    if (!model.props.sourceId) {
      setBlock(null);
      return;
    }
    const acquired = audioService.get(model);
    if (!acquired) {
      setBlock(null);
      return;
    }
    setBlock(acquired.obj);
    acquired.obj.mount();
    return () => {
      acquired.obj.unmount();
      acquired.release();
      setBlock(null);
    };
  }, [audioService, model, model.props.sourceId]);

  return block;
}

/**
 * Embedded audio attachment player combining `@myoxus/ui-facade` `AudioPlayer`,
 * Copilot-independent speech transcription, guarded transcript insertion, and
 * optional AI summary/action-items enrichment.
 */
export function AudioBlockEmbedded({ model }: AttachmentEmbedPreviewProps) {
  const block = useAttachmentMediaBlock(model);
  const transcription = useLiveData(block?.transcriptionBlock$ ?? null);
  const expanded = useLiveData(block?.expanded$ ?? null);

  return (
    <Stack
      data-testid="audio-block-embedded"
      data-myoxus-ui-role="attachment-audio-block"
    >
      {block ? <AttachmentAudioPlayer block={block} /> : null}
      {transcription && expanded ? (
        <TranscriptionBlock model={transcription} />
      ) : null}
    </Stack>
  );
}
