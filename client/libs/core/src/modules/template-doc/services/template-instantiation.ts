// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { Service } from "@myoxus/infra";

import type { DocsService, ResolvedDocEditorKind } from "../../doc";
import {
  buildTemplateVariables,
  type TemplateDateInput,
} from "../../doc/services/template-variables";
import type { RegionalFormatPreferences } from "../../i18n";
import type { TemplateTitlePolicy } from "./source-metadata";
import type {
  TemplateDocService,
  WorkspacePresentationTemplateDescriptor,
} from "./template-doc";
import { materializeInitialPresentationDeck } from "./presentation-template-materializer";
import {
  TemplateInstantiationError,
  waitForTemplateOperation,
} from "./template-instantiation-error";

import type {
  RequestTemplateInputs,
  TemplateInputValues,
} from "./template-inputs";

export interface InstantiateTemplateOptions {
  inputValues?: TemplateInputValues;
  requestInputs?: RequestTemplateInputs;
  signal?: AbortSignal;
  creationContext: TemplateCreationContext;
  date: TemplateDateInput;
  regionalPreferences: RegionalFormatPreferences;
  targetDocId?: string;
  titlePolicy?: TemplateTitlePolicy | "preserve";
}

/** Facts supplied by the creation action, never inferred from navigation. */
export interface TemplateCreationContext {
  readonly parentDocId?: string;
  readonly folderId?: string;
}

export const resolveTemplateDocumentTitle = ({
  dateLabel,
  sourceTitle,
  titlePolicy,
}: {
  dateLabel: string;
  sourceTitle: string;
  titlePolicy: TemplateTitlePolicy | "preserve";
}): string | undefined => {
  const templateTitle = sourceTitle.trim();
  switch (titlePolicy) {
    case "preserve":
      return undefined;
    case "date":
      return dateLabel;
    case "template-date":
      return templateTitle ? `${templateTitle} · ${dateLabel}` : dateLabel;
    case "template":
      return templateTitle || dateLabel;
  }
};

/**
 * The single application boundary for document templates.
 *
 * Picker ranking and builtin reconciliation remain separate concerns. Once a
 * source template has been selected, every Web/Core creation surface comes
 * through this service so title policy, regional variables and rollback do
 * not drift between Sidebar, Starter Bar and Journal.
 */
export class TemplateInstantiationService extends Service {
  private readonly abort = new AbortController();

  constructor(
    private readonly docsService: DocsService,
    private readonly templateDocService: TemplateDocService,
  ) {
    super();
  }

  override dispose() {
    this.abort.abort(new TemplateInstantiationError("cancelled"));
    super.dispose();
  }

  private async resolveEditorKind(
    docId: string,
    signal?: AbortSignal,
  ): Promise<ResolvedDocEditorKind | null> {
    if (
      typeof this.docsService.resolveDocEditorKindAuthoritative === "function"
    ) {
      return await this.docsService.resolveDocEditorKindAuthoritative(
        docId,
        signal,
      );
    }
    const record = this.docsService.list?.doc$(docId)?.value;
    if (record?.confirmedEditorKind$) {
      return record.confirmedEditorKind$.value;
    }
    if (record?.editorKind$?.value) {
      return record.editorKind$.value;
    }
    if (
      typeof this.templateDocService.resolveConfirmedDocEditorKind ===
      "function"
    ) {
      return this.templateDocService.resolveConfirmedDocEditorKind(docId);
    }
    return "standard";
  }

  async updatePageDefault(id?: string): Promise<void> {
    if (id) {
      const signal = AbortSignal.any([
        this.abort.signal,
        AbortSignal.timeout(30_000),
      ]);
      if ((await this.resolveEditorKind(id, signal)) !== "standard") {
        throw new TemplateInstantiationError("source-unavailable");
      }
    }
    await this.templateDocService.setting.updatePageTemplateDocId(id);
  }

  async updateJournalDefault(id?: string): Promise<void> {
    if (id) {
      const signal = AbortSignal.any([
        this.abort.signal,
        AbortSignal.timeout(30_000),
      ]);
      if ((await this.resolveEditorKind(id, signal)) !== "standard") {
        throw new TemplateInstantiationError("source-unavailable");
      }
      if ((await this.docsService.readJournalTemplateInputs(id, signal)).length)
        throw new TemplateInstantiationError("invalid-syntax");
    }
    await this.templateDocService.setting.updateJournalTemplateDocId(id);
  }

  async instantiate(
    sourceDocId: string,
    options: InstantiateTemplateOptions,
  ): Promise<string> {
    const deadline = new AbortController();
    const startTimer = () =>
      setTimeout(
        () => deadline.abort(new TemplateInstantiationError("sync-timeout")),
        30_000,
      );
    let timer = startTimer();
    const signal = AbortSignal.any([
      this.abort.signal,
      deadline.signal,
      ...(options.signal ? [options.signal] : []),
    ]);
    try {
      const source = this.docsService.list.doc$(sourceDocId).value;
      // Selection and application are separate user actions. Re-read the
      // projected source state here so an unmarked or trashed document cannot
      // be applied from a picker snapshot that became stale in between.
      if (
        !source ||
        source.trash$.value ||
        !(await waitForTemplateOperation(
          this.templateDocService.list.isTemplate(sourceDocId),
          signal,
        ))
      ) {
        throw new TemplateInstantiationError("source-unavailable");
      }

      const variables = buildTemplateVariables(
        options.date,
        options.regionalPreferences,
      );
      const editorKind = await this.resolveEditorKind(sourceDocId, signal);
      if (editorKind === "word_document") {
        // WordDocument templates can only instantiate new standalone Text
        // documents, never overwrite an existing Virgultum Page target.
        if (options.targetDocId) {
          throw new TemplateInstantiationError("source-unavailable");
        }
        // Re-verify live server template authority before invoking instantiate_dotx,
        // matching standard Page instantiation's fail-closed server boundary.
        await this.templateDocService.assertDocumentTemplateSource(
          sourceDocId,
          signal,
        );
        const resolvedTitle = resolveTemplateDocumentTitle({
          sourceTitle: source.title$.value ?? "",
          dateLabel: variables.date_long,
          titlePolicy: options.titlePolicy ?? "template",
        });
        return await this.docsService.instantiateWordDocTemplate(sourceDocId, {
          title: resolvedTitle,
          folderId: options.creationContext.folderId,
          signal,
        });
      }
      if (editorKind !== "standard") {
        throw new TemplateInstantiationError("source-unavailable");
      }
      // This protected value is resolved inside the guarded document operation
      // from the explicit day, not admitted through the legacy variable map.
      delete variables["calendar.iso_week_year"];
      return await this.docsService.applyTemplate({
        sourceDocId,
        targetDocId: options.targetDocId,
        creationContext: { ...options.creationContext },
        title: (sourceTitle, defaultPolicy) =>
          resolveTemplateDocumentTitle({
            sourceTitle,
            dateLabel: variables.date_long,
            titlePolicy: options.titlePolicy ?? defaultPolicy,
          }),
        variables,
        inputValues: options.inputValues,
        requestInputs: options.requestInputs
          ? async (names, inputSignal) => {
              // A human filling the form is not a stalled sync operation.
              clearTimeout(timer);
              try {
                return await options.requestInputs!(names, inputSignal);
              } finally {
                timer = startTimer();
              }
            }
          : undefined,
        regionalPreferences: options.regionalPreferences,
        applicationDate: options.date,
        signal,
      });
    } finally {
      clearTimeout(timer);
    }
  }

  /**
   * Instantiates an external workspace-assigned presentation template into a
   * fresh Edgeless document (`primary_mode = "edgeless"`, bound
   * `presentationDeckMeta`, initial Title + Content slides).
   */
  async instantiatePresentationTemplate(
    template: WorkspacePresentationTemplateDescriptor,
    options?: { title?: string; signal?: AbortSignal },
  ): Promise<string> {
    const signal = AbortSignal.any([
      this.abort.signal,
      AbortSignal.timeout(30_000),
      ...(options?.signal ? [options.signal] : []),
    ]);
    const payload = await waitForTemplateOperation(
      this.templateDocService.fetchPresentationLayoutsPayload(
        template.layoutsUrl,
        signal,
      ),
      signal,
    );
    const materialized = materializeInitialPresentationDeck(payload, template, {
      title: options?.title,
    });
    const record = await this.docsService.createPresentationDocFromYjsUpdate({
      title: options?.title?.trim() || template.title,
      update: materialized.update,
      assets: materialized.assets,
      signal,
    });
    return record.id;
  }
}
