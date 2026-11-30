import { DocService, DocsService } from "@myoxus/core/modules/doc";
import { EditorSettingService } from "@myoxus/core/modules/editor-setting";
import { AppThemeService } from "@myoxus/core/modules/theme";
import { type FrameworkProvider } from "@myoxus/infra";
import type { Container } from "@virgultum/editor/global/di";
import { ColorScheme } from "@virgultum/editor/model";
import {
  type ThemeExtension,
  ThemeExtensionIdentifier,
} from "@virgultum/editor/shared/services";
import {
  createSignalFromObservable,
  type Signal,
} from "@virgultum/editor/shared/utils";
import { LifeCycleWatcher, StdIdentifier } from "@virgultum/editor/std";
import { combineLatest, map, of, skip, startWith, type Observable } from "rxjs";

function readInitialColorScheme(): ColorScheme {
  if (typeof document !== "undefined") {
    return document.documentElement.dataset.theme === ColorScheme.Dark
      ? ColorScheme.Dark
      : ColorScheme.Light;
  }
  return ColorScheme.Light;
}

export function getThemeExtension(
  framework: FrameworkProvider,
): typeof LifeCycleWatcher {
  class MyoxusThemeExtension
    extends LifeCycleWatcher
    implements ThemeExtension
  {
    static override readonly key = "myoxus-theme";

    private readonly themes: Map<string, Signal<ColorScheme>> = new Map();

    protected readonly disposables: (() => void)[] = [];

    static override setup(di: Container) {
      super.setup(di);
      di.override(ThemeExtensionIdentifier, MyoxusThemeExtension, [
        StdIdentifier,
      ]);
    }

    getAppTheme() {
      const keyName = "app-theme";
      const cache = this.themes.get(keyName);
      if (cache) return cache;

      const theme$: Observable<ColorScheme> = framework
        .get(AppThemeService)
        .appTheme.theme$.map((theme) => {
          return theme === ColorScheme.Dark
            ? ColorScheme.Dark
            : ColorScheme.Light;
        });
      const { signal: themeSignal, cleanup } =
        createSignalFromObservable<ColorScheme>(
          theme$,
          readInitialColorScheme(),
        );
      this.disposables.push(cleanup);
      this.themes.set(keyName, themeSignal);
      return themeSignal;
    }

    getEdgelessTheme(docId?: string) {
      const doc =
        (docId && framework.get(DocsService).list.doc$(docId).getValue()) ||
        framework.get(DocService).doc;

      const cache = this.themes.get(doc.id);
      if (cache) return cache;

      const appTheme$ = framework.get(AppThemeService).appTheme.theme$;
      const editorSettings = framework.getOptional(EditorSettingService);
      const defaultTheme$: Observable<string> = editorSettings
        ? editorSettings.editorSetting.settings$.map(
            (settings) => settings.edgelessDefaultTheme,
          )
        : of("specified");
      // Explicit in-session per-document overrides via the Edgeless theme
      // property take effect immediately, while initial load follows the
      // active workspace/editor setting so legacy light-stamped docs still
      // honor Dark Mode.
      const sessionDocOverride$: Observable<string | null> =
        doc.edgelessColorTheme$.pipe(
          skip(1),
          map((theme) => theme ?? "system"),
          startWith(null),
        );
      const theme$: Observable<ColorScheme> = combineLatest([
        appTheme$,
        defaultTheme$,
        sessionDocOverride$,
      ]).pipe(
        map(([appTheme, defaultTheme, docOverride]) => {
          const resolved =
            docOverride === ColorScheme.Light ||
            docOverride === ColorScheme.Dark
              ? docOverride
              : docOverride === "system"
                ? (appTheme ?? readInitialColorScheme())
                : defaultTheme === ColorScheme.Light ||
                    defaultTheme === ColorScheme.Dark
                  ? defaultTheme
                  : (appTheme ?? readInitialColorScheme());
          return resolved === ColorScheme.Dark
            ? ColorScheme.Dark
            : ColorScheme.Light;
        }),
      );
      const { signal: themeSignal, cleanup } =
        createSignalFromObservable<ColorScheme>(
          theme$,
          readInitialColorScheme(),
        );
      this.disposables.push(cleanup);
      this.themes.set(doc.id, themeSignal);
      return themeSignal;
    }

    override unmounted() {
      this.dispose();
    }

    dispose() {
      this.disposables.forEach((dispose) => dispose());
    }
  }

  return MyoxusThemeExtension;
}
