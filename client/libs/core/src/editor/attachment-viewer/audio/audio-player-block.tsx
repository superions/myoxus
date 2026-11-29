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
import { LiveData, useLiveData, useService } from "@myoxus/infra";
import {
  AudioPlayer,
  Button,
  Group,
  MyoxusText,
  Paper,
  SettingsNotice,
  Stack,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useState } from "react";

import type { AttachmentEmbedPreviewProps } from "../contracts";
import { TranscriptionBlock } from "./transcription-view";

function computeLiveSeekTime(
  state: string,
  seekOffset: number,
  updateTime: number,
  playbackRate: number,
  duration: number,
): number {
  if (state !== "playing") {
    return Math.min(duration, Math.max(0, seekOffset));
  }
  const elapsedSeconds = ((Date.now() - updateTime) / 1000) * playbackRate;
  return Math.min(duration, Math.max(0, seekOffset + elapsedSeconds));
}

/**
 * Embedded audio attachment player combining `@myoxus/ui-facade` `AudioPlayer`
 * with server-backed speech transcription preview and guarded transcript
 * insertion into the parent document.
 */
export function AudioBlockEmbedded({ model }: AttachmentEmbedPreviewProps) {
  const t = useI18n();
  const aiEnabled = useEnableAI();
  const audioService = useService(AudioAttachmentService);
  const [block, setBlock] = useState<AudioAttachmentBlock | null>(null);

  useEffect(() => {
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
  }, [audioService, model]);

  const readonly$ = useMemo(
    () =>
      model.store?.readonly$
        ? LiveData.fromSignal(model.store.readonly$)
        : null,
    [model.store],
  );
  const liveReadonly = useLiveData(readonly$);
  const isReadonly = liveReadonly ?? Boolean(model.store?.readonly);

  const playbackState = useLiveData(block?.audioMedia.playbackState$ ?? null);
  const stats = useLiveData(block?.audioMedia.stats$ ?? null);
  const mediaLoading = useLiveData(block?.audioMedia.loading$ ?? null) ?? false;
  const expanded = useLiveData(block?.expanded$ ?? null) ?? false;
  const hasTranscription =
    useLiveData(block?.hasTranscription$ ?? null) ?? false;
  const transcriptionBlock = useLiveData(block?.transcriptionBlock$ ?? null);
  const jobStatus = useLiveData(block?.transcriptionJob.status$ ?? null);
  const jobResult = useLiveData(block?.transcriptionJob.result$ ?? null);
  const jobError = useLiveData(block?.transcriptionJob.error$ ?? null);
  const capability = useLiveData(block?.transcriptionJob.capability$ ?? null);
  const transcribing =
    useLiveData(block?.transcriptionJob.transcribing$ ?? null) ?? false;

  const duration = stats?.duration ?? 0;
  const [seekTime, setSeekTime] = useState(0);

  useEffect(() => {
    if (!playbackState) {
      setSeekTime(0);
      return;
    }
    const sync = () => {
      setSeekTime(
        computeLiveSeekTime(
          playbackState.state,
          playbackState.seekOffset,
          playbackState.updateTime,
          playbackState.playbackRate,
          duration,
        ),
      );
    };
    sync();
    if (playbackState.state !== "playing") return;
    const timer = window.setInterval(sync, 250);
    return () => window.clearInterval(timer);
  }, [duration, playbackState]);

  const waveform = useMemo(() => {
    if (!stats?.waveform) return null;
    return Array.from(stats.waveform);
  }, [stats?.waveform]);

  const handleToggleExpanded = useCallback(() => {
    if (!block) return;
    block.expanded$.value = !block.expanded$.value;
  }, [block]);

  const handleInsertTranscript = useCallback(() => {
    if (!block || isReadonly) return;
    block.insertTranscript(t["com.myoxus.audio.transcription.title"]());
  }, [block, isReadonly, t]);

  const handleTranscribe = useCallback(() => {
    if (!block || isReadonly) return;
    void block.transcribe();
  }, [block, isReadonly]);

  const handleResume = useCallback(() => {
    if (!block) return;
    void block.transcriptionJob.restore();
  }, [block]);

  if (!block) return null;

  const hasReadableTranscript =
    hasTranscription ||
    Boolean(jobResult?.text) ||
    Boolean(jobResult?.segments?.length) ||
    jobStatus?.status === TRANSCRIPTION_STATUS_CLAIMED;

  const canStartTranscription =
    aiEnabled &&
    !isReadonly &&
    !transcribing &&
    !hasReadableTranscript &&
    Boolean(
      capability?.enabled && capability?.configured && capability?.allowed,
    );

  const canInsertTranscript =
    !isReadonly && !hasTranscription && Boolean(jobResult?.text);

  const statusText = (() => {
    if (jobStatus?.status === AiJobStatus.Pending) {
      return t["com.myoxus.audio.transcription.queued"]();
    }
    if (
      jobStatus?.status === AiJobStatus.Running ||
      jobStatus?.status === "started"
    ) {
      return t["com.myoxus.audio.transcription.processing"]();
    }
    if (jobStatus?.status === "paused") {
      return t["com.myoxus.audio.transcription.paused"]();
    }
    if (capability && !capability.enabled) {
      return t["com.myoxus.audio.transcription.disabled"]();
    }
    if (capability && !capability.configured) {
      return t["com.myoxus.audio.transcription.unconfigured"]();
    }
    if (capability && !capability.allowed) {
      return t["com.myoxus.audio.transcription.denied"]();
    }
    return null;
  })();

  const transcriptLines = jobResult?.segments?.length
    ? jobResult.segments.map((segment) =>
        [
          segment.startSeconds === undefined
            ? ""
            : transcriptTimestamp(segment.startSeconds),
          segment.speaker ?? "",
          segment.text,
        ]
          .filter(Boolean)
          .join(" "),
      )
    : jobResult?.text
      ? [jobResult.text]
      : [];

  return (
    <Stack
      gap="xs"
      data-testid="audio-block-embedded"
      onClick={(event) => event.stopPropagation()}
      onKeyDown={(event) => event.stopPropagation()}
    >
      <AudioPlayer
        name={model.props.name || "audio"}
        description={statusText}
        waveform={waveform}
        playbackState={playbackState?.state ?? "idle"}
        seekTime={seekTime}
        duration={duration}
        loading={mediaLoading}
        playbackRate={playbackState?.playbackRate ?? 1}
        onPlay={() => block.audioMedia.play()}
        onPause={() => block.audioMedia.pause()}
        onStop={() => block.audioMedia.stop()}
        onSeek={(nextTime) => block.audioMedia.seekTo(nextTime)}
        onPlaybackRateChange={(rate) => block.audioMedia.setPlaybackRate(rate)}
      />

      <Group gap="xs" wrap="wrap">
        {hasReadableTranscript ? (
          <Button
            size="default"
            variant="secondary"
            onClick={handleToggleExpanded}
          >
            {expanded
              ? t["com.myoxus.audio.transcription.hide"]()
              : t["com.myoxus.audio.transcription.show"]()}
          </Button>
        ) : null}

        {canInsertTranscript ? (
          <Button
            size="default"
            variant="primary"
            onClick={handleInsertTranscript}
          >
            {t["com.myoxus.audio.transcription.insert"]()}
          </Button>
        ) : null}

        {canStartTranscription ? (
          <Button size="default" variant="secondary" onClick={handleTranscribe}>
            {t["com.myoxus.audio.transcription.transcribe"]()}
          </Button>
        ) : null}

        {jobStatus?.status === "paused" ? (
          <Button size="default" variant="secondary" onClick={handleResume}>
            {t["com.myoxus.audio.transcription.resume"]()}
          </Button>
        ) : null}
      </Group>

      {jobError ? (
        <SettingsNotice tone="error">{jobError.message}</SettingsNotice>
      ) : null}

      {expanded ? (
        hasTranscription && transcriptionBlock ? (
          <TranscriptionBlock model={transcriptionBlock} />
        ) : transcriptLines.length > 0 ? (
          <Paper
            withBorder
            p="sm"
            radius="sm"
            data-myoxus-ui-role="audio-transcript-preview"
          >
            <Stack gap="xs">
              {transcriptLines.map((line, index) => (
                <MyoxusText
                  key={`${index}-${line.slice(0, 24)}`}
                  component="p"
                  m={0}
                  tone="secondary"
                  typographySlot="body-small"
                >
                  {line}
                </MyoxusText>
              ))}
            </Stack>
          </Paper>
        ) : null
      ) : null}
    </Stack>
  );
}
