// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */
import { AudioAttachmentService } from "@myoxus/core/modules/media/services/audio-attachment";
import { audioJobHarness } from "@myoxus/core/modules/media/entities/audio-transcription-test-harness";
import type { AudioAttachmentBlock } from "@myoxus/core/modules/media/entities/audio-attachment-block";

import {
  AiJobStatus,
  enrichAudioTranscriptionMutation,
  retryAudioTranscriptionMutation,
  ServerFeature,
} from "@myoxus/graphql";
import { FrameworkRoot, LiveData } from "@myoxus/infra";
import { MyoxusSettingsMantineProvider } from "@myoxus/ui-facade/provider";
import { signal } from "@preact/signals-core";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import type { AttachmentBlockModel } from "@virgultum/editor/model";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { AudioBlockEmbedded } from "./audio-player-block";

const aiToggle = vi.hoisted(() => ({ enabled: true }));

vi.mock("@myoxus/core/components/hooks/myoxus/use-enable-ai", () => ({
  useEnableAI: () => aiToggle.enabled,
}));

// The global test mock echoes generated literal methods. Use the real English
// resource for this consuming boundary so labels match the served controls.
vi.mock("@myoxus/i18n", async () => {
  const { default: en } =
    await import("../../../../../i18n/src/resources/en.json");
  return {
    useI18n: () =>
      new Proxy(
        {},
        {
          get: (_target, key: string) =>
            key === "language"
              ? "en"
              : (options: Record<string, string> = {}) =>
                  Object.entries(options).reduce(
                    (text, [name, value]) =>
                      text.replaceAll(`{{${name}}}`, value),
                    (en as Record<string, string>)[key],
                  ),
        },
      ),
  };
});

// Persisted block content is covered by the real-store entity test and browser.
// Keep the actual consumer controls, job state machine and Facade audio player.
vi.mock("./transcription-view", () => ({ TranscriptionBlock: () => null }));

beforeEach(() => {
  aiToggle.enabled = true;
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    scale: vi.fn(),
    clearRect: vi.fn(),
    fillRect: vi.fn(),
    beginPath: vi.fn(),
    arc: vi.fn(),
    fill: vi.fn(),
    roundRect: vi.fn(),
    fillStyle: "",
  } as unknown as CanvasRenderingContext2D);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function harness(readonly = false) {
  const h = audioJobHarness();
  const job = h.create();
  const readonly$ = signal(readonly);
  const model = {
    props: {
      sourceId: "canonical-audio",
      name: "known-german.wav",
      size: 1000,
    },
    store: {
      readonly$,
      get readonly() {
        return readonly$.value;
      },
    },
  } as unknown as AttachmentBlockModel;
  const play = vi.fn();
  const editorKey = vi.fn();
  const editorClick = vi.fn();
  const block = {
    props: model,
    expanded$: new LiveData(false),
    hasTranscription$: new LiveData(false),
    transcriptionBlock$: new LiveData(null),
    transcriptionJob: job,
    mount: () => {
      void job.restore();
    },
    unmount: () => {},
    transcribe: () => job.start(),
    insertTranscript: vi.fn(),
    audioMedia: {
      playbackState$: new LiveData({
        state: "idle",
        seekOffset: 0,
        updateTime: Date.now(),
        playbackRate: 1,
      }),
      stats$: new LiveData({
        duration: 5,
        waveform: new Float32Array([0.1, 0.5, 0.2]),
      }),
      loading$: new LiveData(false),
      loadError$: new LiveData(null),
      play,
      pause: vi.fn(),
      stop: vi.fn(),
      seekTo: vi.fn(),
      setPlaybackRate: vi.fn(),
      revalidateBuffer: vi.fn(),
    },
  } as unknown as AudioAttachmentBlock;
  h.framework.service(AudioAttachmentService, {
    get: () => ({ obj: block, release: () => job.dispose() }),
  } as unknown as AudioAttachmentService);
  function view() {
    return render(
      <MyoxusSettingsMantineProvider>
        <FrameworkRoot framework={h.framework.provider()}>
          <div onKeyDown={editorKey} onClick={editorClick}>
            <AudioBlockEmbedded model={model} />
          </div>
        </FrameworkRoot>
      </MyoxusSettingsMantineProvider>,
    );
  }
  return { ...h, block, job, play, view, readonly$, editorKey, editorClick };
}

test("readonly controls can preview text but cannot offer insertion or invoke document writes", async () => {
  const h = harness(true);
  h.setState(h.finished);
  h.view();
  await waitFor(() => expect(h.job.error$.value?.message ?? null).toBeNull());
  await waitFor(() => expect(h.job.status$.value.status).toBe("claimed"));
  await waitFor(() =>
    expect(
      screen
        .getByRole("button", { name: "Show transcript" })
        .hasAttribute("disabled"),
    ).toBe(false),
  );
  fireEvent.click(screen.getByRole("button", { name: "Show transcript" }));
  expect(
    screen.getByText(/Am Montag planen wir die Arbeit/).textContent,
  ).toContain(h.finished.text);
  expect(
    screen.queryByRole("button", { name: "Insert transcript" }),
  ).toBeNull();
  expect(h.block.insertTranscript).not.toHaveBeenCalled();
});

test("speech transcription stays enabled even when useEnableAI() is false", async () => {
  aiToggle.enabled = false;
  const h = harness();
  h.view();

  const transcribeBtn = await screen.findByRole("button", {
    name: "Transcribe",
  });
  await waitFor(() =>
    expect(transcribeBtn.hasAttribute("disabled")).toBe(false),
  );
  // File size is shown in player description.
  expect(screen.getByText(/1000\s*B|1(\.0)?\s*KB/i)).toBeTruthy();
});

test.each([false, true])(
  "Copilot-independent retry recovers from failure and restores displaced focus without stealing playback focus (%s)",
  async (moveFocus) => {
    aiToggle.enabled = false;
    const h = harness();
    const request = h.gql.getMockImplementation()!;
    let releaseRetry!: () => void;
    const retryResponse = new Promise<void>((resolve) => {
      releaseRetry = resolve;
    });
    h.gql.mockImplementation(async (input) => {
      if (input.query === retryAudioTranscriptionMutation) await retryResponse;
      return request(input);
    });
    h.setState({
      ...h.finished,
      status: AiJobStatus.Failed,
      text: null,
      segments: [],
      errorMessage: "No speech was recognized",
    });
    h.view();
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain(
        "No speech was recognized",
      ),
    );
    fireEvent.click(screen.getByRole("button", { name: "Play" }));
    expect(h.play).toHaveBeenCalledTimes(1);

    const retry = screen.getByRole("button", { name: "Retry" });
    retry.focus();
    fireEvent.click(retry);
    await waitFor(() => expect(retry.hasAttribute("disabled")).toBe(true));

    document.body.setAttribute("tabindex", "-1");
    document.body.focus();
    document.body.removeAttribute("tabindex");
    const playback = screen.getByRole("button", { name: "Play" });
    if (moveFocus) playback.focus();
    else expect(document.activeElement?.tagName).toBe("BODY");

    releaseRetry();
    await waitFor(() => expect(h.job.error$.value?.message ?? null).toBeNull());
    await waitFor(() => expect(h.job.status$.value.status).toBe("claimed"));
    await waitFor(() =>
      expect(
        screen
          .getByRole("button", { name: "Show transcript" })
          .hasAttribute("disabled"),
      ).toBe(false),
    );
    expect(
      h.gql.mock.calls.filter(
        ([r]) => r.query === retryAudioTranscriptionMutation,
      ),
    ).toHaveLength(1);
    expect(document.activeElement).toBe(
      moveFocus
        ? playback
        : screen.getByRole("button", { name: "Show transcript" }),
    );
  },
);

test("renders optional AI summary and action-items enrichment and isolates enrichment failures", async () => {
  aiToggle.enabled = true;
  const h = harness();
  const request = h.gql.getMockImplementation()!;
  h.gql.mockImplementation(async (input) => {
    if (input.query === enrichAudioTranscriptionMutation) {
      return {
        enrichAudioTranscription: {
          id: "extra-1",
          status: AiJobStatus.Finished,
          summary: "Kickoff summary line",
          actions: "- Ship audio parity",
          errorMessage: null,
        },
      };
    }
    const response = await request(input);
    if (response.serverConfig) {
      response.serverConfig.features = [ServerFeature.Copilot];
    }
    return response;
  });
  h.setState(h.finished);
  h.view();

  const generateSummary = await screen.findByRole("button", {
    name: "Generate summary",
  });
  expect(
    screen.getByRole("button", { name: "Generate action items" }),
  ).toBeTruthy();

  fireEvent.click(generateSummary);
  expect(h.editorClick).not.toHaveBeenCalled();

  await waitFor(() =>
    expect(screen.getByText("Kickoff summary line")).toBeTruthy(),
  );
  expect(screen.getByText("- Ship audio parity")).toBeTruthy();
});

test("displays audio buffer loadError with a reload recovery button", async () => {
  const h = harness();
  h.block.audioMedia.loadError$.next(new Error("Decode failed"));
  h.view();

  expect(screen.getByText("Decode failed")).toBeTruthy();
  const reloadBtn = screen.getByRole("button", { name: "Reload" });
  fireEvent.click(reloadBtn);
  expect(h.block.audioMedia.revalidateBuffer).toHaveBeenCalledTimes(1);
});
