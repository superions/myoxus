import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { inferOpenMode } from "@myoxus/core/utils";
import { useI18n } from "@myoxus/i18n";
import {
  DualLinkIcon,
  InformationIcon,
  TemplateIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  InlineLink,
  Menu,
  MenuDetailRow,
  MenuInlineText,
  MenuItem,
  type MenuProps,
  MenuScrollableSection,
  MenuSection,
} from "@myoxus/ui-facade";
import { type MouseEvent, useEffect, useMemo, useRef } from "react";

import { type DocRecord, DocsService } from "../../doc";
import { DocDisplayMetaService } from "../../doc-display-meta";
import { WorkbenchService } from "../../workbench/services/workbench";
import {
  type LoadTemplateSuggestionsOptions,
  type TemplateCategoryFilter,
  TemplateDocService,
  type TemplateSuggestionMenuItem,
  TemplateSuggestionSurface,
} from "../services/template-doc";
import { formatTemplateDisplayTitle } from "../services/template-display-title";
interface CommonProps {
  disabled?: boolean;
  onSelect?: (docId: string) => void;
  onSelectTemplate?: (item: TemplateSuggestionMenuItem) => void;
  asLink?: boolean;
  suggestionSurface?: TemplateSuggestionSurface;
  suggestionRequest?: LoadTemplateSuggestionsOptions;
}

interface DocItemProps extends CommonProps {
  doc: DocRecord;
}

const DocItem = ({
  doc,
  onSelect,
  onSelectTemplate,
  asLink,
  disabled,
}: DocItemProps) => {
  const docDisplayService = useService(DocDisplayMetaService);
  const workbench = useService(WorkbenchService).workbench;
  const Icon = useLiveData(docDisplayService.icon$(doc.id));
  const rawTitle = useLiveData(docDisplayService.title$(doc.id));
  const displayTitle = formatTemplateDisplayTitle(rawTitle);

  const onClick = useAsyncCallback(
    async (e: MouseEvent<HTMLElement>) => {
      if (disabled) return;
      onSelect?.(doc.id);
      onSelectTemplate?.({
        templateId: doc.id,
        templateDocId: doc.id,
        title: displayTitle || doc.id,
        description: null,
        origin: "unknown",
        updatedAt: doc.updatedAt$.value ?? null,
        category: null,
        tags: [],
        score: 0,
        reasons: [],
        instanceState: "local",
        available: true,
        protectedSource: false,
      });
      if (asLink) {
        workbench.openDoc(doc.id, { at: inferOpenMode(e) });
      }
    },
    [
      asLink,
      disabled,
      displayTitle,
      doc.id,
      onSelect,
      onSelectTemplate,
      workbench,
    ],
  );

  return (
    <MenuItem
      disabled={disabled}
      prefixIcon={<Icon />}
      onClick={onClick}
      onAuxClick={onClick}
      data-testid={`template-doc-item-${doc.id}`}
    >
      {displayTitle}
    </MenuItem>
  );
};

interface SuggestionItemProps extends CommonProps {
  item: TemplateSuggestionMenuItem;
}

/**
 * Resolves the optional trailing status label for a suggestion menu item.
 * Detached templates remain locally usable and must never surface internal
 * registry lifecycle jargon (`Detached`/`Abgekoppelt`) to end users.
 */
export function resolveSuggestionStateLabel(
  item: Pick<TemplateSuggestionMenuItem, "available" | "reasons">,
  t: ReturnType<typeof useI18n>,
): string | null {
  if (item.reasons.includes("IncompatibleClient")) {
    return t["com.myoxus.templates.library.readiness.client-incompatible"]();
  }
  if (item.reasons.includes("AccessDenied")) {
    return t["com.myoxus.templates.library.readiness.access-denied"]();
  }
  if (item.reasons.includes("RetryableFailure")) {
    return t["com.myoxus.templates.library.readiness.retryable-failure"]();
  }
  if (item.reasons.includes("SourceMissing")) {
    return t["com.myoxus.templates.library.readiness.source-missing"]();
  }
  if (item.reasons.includes("Preparing")) {
    return t["com.myoxus.templates.library.readiness.preparing"]();
  }
  if (item.reasons.includes("ReconcileRequired")) {
    return t["com.myoxus.template-list.reconcile-required"]();
  }
  if (!item.available) {
    return t["com.myoxus.template-list.unavailable"]();
  }
  return null;
}

/**
 * Resolves the visible label for a template suggestion item, stripping raw
 * placeholders and falling back to localized "Untitled" for blank titles
 * (such as newly created custom templates before the user types a heading).
 */
export function resolveSuggestionDisplayTitle(
  item: Pick<TemplateSuggestionMenuItem, "title" | "reasons">,
  t: ReturnType<typeof useI18n>,
): string {
  if (item.reasons.includes("AccessDenied")) {
    return t["com.myoxus.templates.library.source.restricted"]();
  }
  return formatTemplateDisplayTitle(item.title) || t["Untitled"]();
}

const SuggestionItem = ({
  item,
  onSelect,
  onSelectTemplate,
  asLink,
  disabled,
  suggestionRequest,
}: SuggestionItemProps) => {
  const t = useI18n();
  const templateDocService = useService(TemplateDocService);
  const workbench = useService(WorkbenchService).workbench;
  const docId = item.templateDocId;
  const title = resolveSuggestionDisplayTitle(item, t);
  const stateLabel = resolveSuggestionStateLabel(item, t);
  const onClick = useAsyncCallback(
    async (e: MouseEvent<HTMLElement>) => {
      if (disabled || !docId || !item.available) return;
      if (
        !suggestionRequest ||
        !(await templateDocService.revalidateTemplateSuggestion(
          item.templateId,
          docId,
          suggestionRequest,
          item.sourceRevisionId,
        ))
      ) {
        return;
      }
      onSelect?.(docId);
      onSelectTemplate?.({ ...item, title });
      if (asLink) {
        workbench.openDoc(docId, { at: inferOpenMode(e) });
      }
    },
    [
      asLink,
      disabled,
      docId,
      item,
      item.available,
      onSelect,
      onSelectTemplate,
      templateDocService,
      suggestionRequest,
      title,
      workbench,
    ],
  );

  return (
    <MenuItem
      prefixIcon={<TemplateIcon />}
      onClick={onClick}
      onAuxClick={onClick}
      disabled={disabled || !docId || !item.available}
      suffix={
        stateLabel ? (
          <MenuInlineText tone="secondary">{stateLabel}</MenuInlineText>
        ) : null
      }
      data-testid={`template-suggestion-item-${item.templateId}`}
    >
      {title}
    </MenuItem>
  );
};

const TemplateMenuStatus = ({ children }: { children: React.ReactNode }) => (
  <MenuDetailRow data-myoxus-ui-role="template-menu-status-row">
    <MenuInlineText prefixIcon={<InformationIcon />} tone="secondary">
      {children}
    </MenuInlineText>
  </MenuDetailRow>
);

const Empty = () => {
  const t = useI18n();
  return (
    <MenuDetailRow
      data-myoxus-ui-role="template-menu-empty-row"
      right={
        <InlineLink
          href={BUILD_CONFIG.docsUrl}
          target="_blank"
          rel="noopener noreferrer"
          prefix={<DualLinkIcon aria-hidden />}
        >
          {t["com.myoxus.docs.header"]()}
        </InlineLink>
      }
    >
      <MenuInlineText prefixIcon={<InformationIcon />} tone="secondary">
        {t["com.myoxus.template-list.empty"]()}
      </MenuInlineText>
    </MenuDetailRow>
  );
};

interface TemplateListMenuContentProps extends CommonProps {
  prefixItems?: React.ReactNode;
  suffixItems?: React.ReactNode;
  /**
   * Optional category narrowing within the selected suggestion surface.
   * Menus without an explicit surface use ordinary document eligibility.
   */
  categoryFilter?: TemplateCategoryFilter;
  suggestionInput?: Omit<
    LoadTemplateSuggestionsOptions,
    "surface" | "locale" | "categoryFilter"
  >;
}
const EMPTY_TEMPLATE_DOCS: DocRecord[] = [];

/**
 * Surface-backed template pickers are owned by `templateSuggestions$`
 * (server-paginated in cloud workspaces, local-service-backed offline).
 * Suppress local `templateDocs$` whenever `suggestionSurface` is set so
 * uncategorized building blocks never leak during idle/loading/error states
 * or below "Load more". Pickers without a surface (e.g. workspace settings)
 * keep their existing `DocItem` list.
 */
const isExcludedFromRemainingTemplateDocs = (doc: DocRecord) =>
  doc.confirmedEditorKind$
    ? doc.confirmedEditorKind$.value !== "standard"
    : doc.editorKind$?.value === "word_document";

export function selectRemainingTemplateDocs(
  suggestionSurface: TemplateSuggestionSurface | undefined,
  templateDocs: DocRecord[],
): DocRecord[] {
  if (suggestionSurface) return EMPTY_TEMPLATE_DOCS;
  const hasExcluded = templateDocs.some(isExcludedFromRemainingTemplateDocs);
  return hasExcluded
    ? templateDocs.filter((doc) => !isExcludedFromRemainingTemplateDocs(doc))
    : templateDocs;
}

/**
 * Surface-backed template menus remain in loading state until the requested
 * surface reaches `"ready"` or `"error"`, preventing a false `<Empty />` flash
 * on initial mount, surface switches, or offline local reconciliation.
 */
export function isSuggestionMenuLoading(
  suggestionSurface: TemplateSuggestionSurface | undefined,
  suggestions: Pick<
    ReturnType<TemplateDocService["templateSuggestions$"]["getValue"]>,
    "surface" | "status"
  >,
  settingsLoading: boolean,
): boolean {
  if (settingsLoading) return true;
  if (!suggestionSurface) return false;
  return (
    suggestions.surface !== suggestionSurface ||
    suggestions.status === "idle" ||
    suggestions.status === "loading"
  );
}

export const TemplateListMenuContent = ({
  prefixItems,
  suffixItems,
  categoryFilter,
  suggestionInput,
  suggestionSurface,
  ...props
}: TemplateListMenuContentProps) => {
  const templateDocService = useService(TemplateDocService);
  const t = useI18n();
  const suggestionRequest = useMemo(
    () =>
      suggestionSurface
        ? {
            ...suggestionInput,
            surface: suggestionSurface,
            categoryFilter,
            locale: t.language,
          }
        : undefined,
    [categoryFilter, suggestionInput, suggestionSurface, t.language],
  );
  const suggestions = useLiveData(templateDocService.templateSuggestions$);
  const settingsLoading = useLiveData(templateDocService.setting.loading$);
  const templateDocs =
    useLiveData(
      useMemo(
        () =>
          suggestionSurface
            ? null
            : templateDocService.templateDocs$(
                categoryFilter,
                TemplateSuggestionSurface.AllPagesNewPage,
              ),
        [categoryFilter, suggestionSurface, templateDocService],
      ),
    ) ?? EMPTY_TEMPLATE_DOCS;
  const shouldUseSuggestions =
    suggestionSurface &&
    suggestions.surface === suggestionSurface &&
    suggestions.status === "ready";
  const isLoading = isSuggestionMenuLoading(
    suggestionSurface,
    suggestions,
    Boolean(settingsLoading),
  );
  const isError =
    suggestionSurface &&
    suggestions.surface === suggestionSurface &&
    suggestions.status === "error";
  const suggestionItems = useMemo(
    () =>
      shouldUseSuggestions
        ? suggestionSurface === TemplateSuggestionSurface.Library
          ? suggestions.items
          : suggestions.items.filter(
              (item) => item.editorKind !== "word_document",
            )
        : [],
    [shouldUseSuggestions, suggestionSurface, suggestions.items],
  );
  const hasContinuation = Boolean(
    shouldUseSuggestions && suggestions.hasNextPage,
  );
  const remainingTemplateDocs = useMemo(
    () => selectRemainingTemplateDocs(suggestionSurface, templateDocs),
    [suggestionSurface, templateDocs],
  );
  useEffect(() => {
    if (!suggestionSurface) return;
    return templateDocService.openTemplateSuggestionMenu(suggestionRequest!);
  }, [
    categoryFilter,
    suggestionSurface,
    suggestionInput,
    suggestionRequest,
    t.language,
    templateDocService,
  ]);
  useEffect(() => {
    if (
      !suggestionRequest ||
      !shouldUseSuggestions ||
      !suggestions.hasNextPage ||
      suggestions.error
    )
      return;
    const frame = requestAnimationFrame(() => {
      void templateDocService.prepareTemplateSuggestionContinuation(
        suggestionRequest,
      );
    });
    return () => cancelAnimationFrame(frame);
  }, [
    suggestionRequest,
    shouldUseSuggestions,
    suggestions.endCursor,
    suggestions.hasNextPage,
    suggestions.error,
    templateDocService,
  ]);

  return (
    <MenuSection>
      {prefixItems}
      {isLoading ? (
        <TemplateMenuStatus>
          {t["com.myoxus.template-list.loading"]()}
        </TemplateMenuStatus>
      ) : null}
      {isError ? (
        <>
          <TemplateMenuStatus>
            {t["com.myoxus.template-list.load-error"]()}
          </TemplateMenuStatus>
          <MenuItem
            onClick={() => {
              if (!suggestionSurface) return;
              void templateDocService.loadTemplateSuggestions(
                suggestionRequest!,
              );
            }}
          >
            {t["Retry"]()}
          </MenuItem>
        </>
      ) : null}
      {suggestionItems.length ||
      remainingTemplateDocs.length ||
      hasContinuation ? (
        <>
          {suggestionItems.map((item) => (
            <SuggestionItem
              key={item.templateId}
              item={item}
              suggestionRequest={suggestionRequest}
              {...props}
            />
          ))}
          {hasContinuation ? (
            <MenuItem
              closeMenuOnClick={false}
              aria-busy={suggestions.loadingMore || undefined}
              aria-disabled={suggestions.loadingMore || undefined}
              data-testid="template-suggestions-more"
              prefixIcon={<span aria-hidden="true" />}
              onClick={async (event) => {
                if (!suggestionRequest || suggestions.loadingMore) return;
                const control = event.currentTarget;
                const menu = control.closest<HTMLElement>('[role="menu"]');
                const result = await templateDocService.loadTemplateSuggestions(
                  {
                    ...suggestionRequest,
                    after: suggestions.endCursor,
                  },
                );
                if (result.status === "ready" && !result.hasNextPage)
                  requestAnimationFrame(() => {
                    // The last continuation removes its focused control. Restore
                    // the still-open native menu only if focus was otherwise lost.
                    if (
                      !control.isConnected &&
                      menu?.isConnected &&
                      menu.dataset.myoxusUiOpen === "true" &&
                      document.activeElement === document.body
                    )
                      menu.focus();
                  });
              }}
            >
              {suggestions.error
                ? t.Retry()
                : t["com.myoxus.history.confirm-restore-modal.load-more"]()}
            </MenuItem>
          ) : null}
          {remainingTemplateDocs.map((doc) => (
            <DocItem key={doc.id} doc={doc} {...props} />
          ))}
        </>
      ) : !isLoading && !isError ? (
        <Empty />
      ) : null}
      {suffixItems}
    </MenuSection>
  );
};

export const TemplateListMenuContentScrollable = (
  props: TemplateListMenuContentProps,
) => {
  return (
    <MenuScrollableSection maxHeight="default">
      <TemplateListMenuContent {...props} />
    </MenuScrollableSection>
  );
};

interface TemplateListMenuProps
  extends TemplateListMenuContentProps, Omit<MenuProps, "items"> {}
export const TemplateListMenu = ({
  children,
  onSelect,
  onSelectTemplate,
  disabled,
  asLink,
  prefixItems,
  suffixItems,
  categoryFilter,
  suggestionSurface,
  suggestionInput,
  contentOptions,
  rootOptions,
  ...otherProps
}: TemplateListMenuProps) => {
  const templateDocService = useService(TemplateDocService);
  const t = useI18n();
  const closeMenu = useRef<(() => void) | undefined>(undefined);
  useEffect(() => () => closeMenu.current?.(), []);
  return (
    <Menu
      items={
        <TemplateListMenuContentScrollable
          disabled={disabled}
          onSelect={onSelect}
          onSelectTemplate={onSelectTemplate}
          asLink={asLink}
          prefixItems={prefixItems}
          suffixItems={suffixItems}
          categoryFilter={categoryFilter}
          suggestionSurface={suggestionSurface}
          suggestionInput={suggestionInput}
        />
      }
      contentOptions={{
        panelWidth: "display",
        ...contentOptions,
      }}
      rootOptions={{
        ...rootOptions,
        onOpen: () => {
          rootOptions?.onOpen?.();
          closeMenu.current?.();
          if (suggestionSurface)
            closeMenu.current = templateDocService.openTemplateSuggestionMenu({
              ...suggestionInput,
              surface: suggestionSurface,
              categoryFilter,
              locale: t.language,
            });
        },
        onClose: () => {
          closeMenu.current?.();
          if (suggestionSurface)
            templateDocService.closeTemplateSuggestionMenu({
              ...suggestionInput,
              surface: suggestionSurface,
              categoryFilter,
              locale: t.language,
            });
          closeMenu.current = undefined;
          rootOptions?.onClose?.();
        },
      }}
      {...otherProps}
    >
      {children}
    </Menu>
  );
};

export const TemplateListMenuAdd = () => {
  const t = useI18n();
  const docsService = useService(DocsService);
  const workbench = useService(WorkbenchService).workbench;

  const createNewTemplate = useAsyncCallback(
    async (e: React.MouseEvent<HTMLElement>) => {
      const openMode = inferOpenMode(e);
      const record = await docsService.createTemplateDoc({}, "custom");
      workbench.openDoc(record.id, { at: openMode });
    },
    [docsService, workbench],
  );

  return (
    <MenuItem
      data-testid="template-doc-item-create"
      prefixIcon={<TemplateIcon />}
      onClick={createNewTemplate}
      onAuxClick={createNewTemplate}
    >
      {t["com.myoxus.template-list.create-new"]()}
    </MenuItem>
  );
};
