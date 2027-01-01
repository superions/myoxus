/**
 * Content Templates Level-2 section for `/adminfrontend/templates`.
 *
 * Extracted as a dedicated child component so `TemplatesPage` keeps Level-1
 * `AdminSubnav` cleanly separated from Level-2 pill `Tabs`.
 */
import { useI18n } from "@myoxus/i18n";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@myoxus/ui-facade";

import { ArchiveTab } from "./archive-tab";
import { AssignmentsTab } from "./assignments-tab";
import { CatalogTab } from "./catalog-tab";
import { DefaultPoliciesTab } from "./default-policies-tab";
import { ImportTab } from "./import-tab";
import { JobsTab } from "./jobs-tab";
import { VersionsTab } from "./versions-tab";

export const CONTENT_SUBTAB_IDS = [
  "catalog",
  "default-policies",
  "import",
  "versions",
  "assignments",
  "jobs",
  "archive",
] as const;

export type ContentSubtabId = (typeof CONTENT_SUBTAB_IDS)[number];

function contentSubtabLabel(
  i18n: ReturnType<typeof useI18n>,
  value: ContentSubtabId,
): string {
  switch (value) {
    case "catalog":
      return i18n.t("admin.templates.tab.catalog");
    case "default-policies":
      return i18n.t("admin.templates.tab.default-policies");
    case "import":
      return i18n.t("admin.templates.tab.import");
    case "versions":
      return i18n.t("admin.templates.tab.versions");
    case "assignments":
      return i18n.t("admin.templates.tab.assignments");
    case "jobs":
      return i18n.t("admin.templates.tab.jobs");
    case "archive":
      return i18n.t("admin.templates.tab.archive");
  }
}

export function ContentTemplatesSection({
  activeSubtab,
  onSubtabChange,
}: {
  activeSubtab: ContentSubtabId;
  onSubtabChange: (next: string) => void;
}) {
  const i18n = useI18n();
  return (
    <Tabs
      value={activeSubtab}
      onValueChange={onSubtabChange}
      layout="embedded"
      variant="pills"
    >
      <TabsList data-testid="templates-content-subnav">
        {CONTENT_SUBTAB_IDS.map((value) => (
          <TabsTrigger
            key={value}
            value={value}
            data-testid={`templates-tab-${value}`}
          >
            {contentSubtabLabel(i18n, value)}
          </TabsTrigger>
        ))}
      </TabsList>

      <TabsContent value="catalog" layout="stack">
        {activeSubtab === "catalog" ? <CatalogTab /> : null}
      </TabsContent>

      <TabsContent value="default-policies" layout="stack">
        {activeSubtab === "default-policies" ? <DefaultPoliciesTab /> : null}
      </TabsContent>

      <TabsContent value="import" layout="stack">
        {activeSubtab === "import" ? <ImportTab /> : null}
      </TabsContent>

      <TabsContent value="versions" layout="stack">
        {activeSubtab === "versions" ? <VersionsTab /> : null}
      </TabsContent>

      <TabsContent value="assignments" layout="stack">
        {activeSubtab === "assignments" ? <AssignmentsTab /> : null}
      </TabsContent>

      <TabsContent value="jobs" layout="stack">
        {activeSubtab === "jobs" ? <JobsTab /> : null}
      </TabsContent>

      <TabsContent value="archive" layout="stack">
        {activeSubtab === "archive" ? <ArchiveTab /> : null}
      </TabsContent>
    </Tabs>
  );
}
