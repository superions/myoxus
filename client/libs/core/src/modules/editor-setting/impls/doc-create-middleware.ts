import { Service } from "@myoxus/infra";

import type { DocCreateMiddleware, DocRecord } from "../../doc";
import type { DocCreateOptions } from "../../doc/types";
import type { AppThemeService } from "../../theme";
import type { EdgelessDefaultTheme } from "../schema";
import type { EditorSettingService } from "../services/editor-setting";

const getValueByDefaultTheme = (
  defaultTheme: EdgelessDefaultTheme,
  _currentAppTheme: string,
) => {
  switch (defaultTheme) {
    case "dark":
      return "dark";
    case "light":
      return "light";
    case "specified":
    case "auto":
      return "system";
    default:
      return "system";
  }
};

export class EditorSettingDocCreateMiddleware
  extends Service
  implements DocCreateMiddleware
{
  constructor(
    private readonly editorSettingService: EditorSettingService,
    private readonly appThemeService: AppThemeService,
  ) {
    super();
  }
  beforeCreate(docCreateOptions: DocCreateOptions): DocCreateOptions {
    // clone the docCreateOptions to avoid mutating the original object
    docCreateOptions = {
      ...docCreateOptions,
    };

    const preferMode =
      this.editorSettingService.editorSetting.settings$.value.newDocDefaultMode;
    const mode = preferMode === "ask" ? "page" : preferMode;
    docCreateOptions.primaryMode ??= mode;

    docCreateOptions.docProps = {
      ...docCreateOptions.docProps,
      note: this.editorSettingService.editorSetting.get("myoxus:note"),
    };

    return docCreateOptions;
  }

  afterCreate(doc: DocRecord, _docCreateOptions: DocCreateOptions) {
    const edgelessDefaultTheme = getValueByDefaultTheme(
      this.editorSettingService.editorSetting.get("edgelessDefaultTheme"),
      this.appThemeService.appTheme.theme$.value ?? "light",
    );
    // Unset `edgelessColorTheme` defaults to `"system"` across theme, filter,
    // and group-by consumers; only persist explicit `"dark"`/`"light"` overrides
    // so blank document creation does not fire a redundant metadata mutation.
    if (edgelessDefaultTheme !== "system") {
      void doc.setEdgelessColorTheme(edgelessDefaultTheme);
    }
  }
}
