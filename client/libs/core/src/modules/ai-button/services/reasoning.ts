import { LiveData, Service } from "@myoxus/infra";
import {
  createSignalFromObservable,
  type Signal,
} from "@virgultum/editor/shared/utils";

import type { UserPreferencesService } from "../../server";

export class AIReasoningService extends Service {
  constructor(private readonly userPreferencesService: UserPreferencesService) {
    super();

    const { signal: enabled, cleanup: enabledCleanup } =
      createSignalFromObservable<boolean | undefined>(
        this._enabled$,
        undefined,
      );
    const { signal: level, cleanup: levelCleanup } = createSignalFromObservable<
      string | undefined
    >(this._level$, undefined);
    this.enabled = enabled;
    this.level = level;
    this.disposables.push(enabledCleanup, levelCleanup);
  }

  enabled: Signal<boolean | undefined>;
  level: Signal<string | undefined>;

  private readonly _enabled$ = LiveData.from(
    this.userPreferencesService.userPreferences$.map(
      (preferences) => preferences?.effectiveValues.aiReasoningEnabled,
    ),
    undefined,
  );

  private readonly _level$ = LiveData.from(
    this.userPreferencesService.userPreferences$.map(
      (preferences) =>
        preferences?.effectiveValues.aiReasoningEffort ?? undefined,
    ),
    undefined,
  );

  setEnabled = (enabled: boolean) => {
    void this.userPreferencesService.update({ aiReasoningEnabled: enabled });
  };

  setLevel = (level: string | null) => {
    const normalized = level?.trim() || null;
    const lowered = normalized?.toLowerCase() ?? "";
    void this.userPreferencesService.update({
      aiReasoningEffort: normalized,
      aiReasoningEnabled: normalized
        ? !["off", "none", "disabled", "false"].includes(lowered)
        : false,
    });
  };
}
