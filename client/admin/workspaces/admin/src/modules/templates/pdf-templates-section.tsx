/**
 * PDF / Typst Templates Level-2 section for `/adminfrontend/templates?tab=pdf`.
 *
 * Extracted as a dedicated child component so `TemplatesPage` keeps Level-1
 * `AdminSubnav` cleanly separated from Level-2 pill `Tabs`.
 */
import { useI18n } from "@myoxus/i18n";
import {
  SettingsDetailHeader,
  Stack,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
} from "@myoxus/ui-facade";

import { TemplatesTab as PdfTemplatesTab } from "../pdf-export/components/templates-tab";
import { WorkspacesTab as PdfWorkspacesTab } from "../pdf-export/components/workspaces-tab";

export const PDF_SUBTAB_IDS = ["templates", "workspaces"] as const;

export type PdfSubtabId = (typeof PDF_SUBTAB_IDS)[number];

function pdfSubtabLabel(
  i18n: ReturnType<typeof useI18n>,
  value: PdfSubtabId,
): string {
  switch (value) {
    case "templates":
      return i18n.t("admin.pdf-export.tab.templates");
    case "workspaces":
      return i18n.t("admin.pdf-export.tab.workspaces");
  }
}

export function PdfTemplatesSection({
  activeSubtab,
  onSubtabChange,
}: {
  activeSubtab: PdfSubtabId;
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
      <TabsList data-testid="templates-pdf-subnav">
        {PDF_SUBTAB_IDS.map((value) => (
          <TabsTrigger
            key={value}
            value={value}
            data-testid={`templates-pdf-tab-${value}`}
          >
            {pdfSubtabLabel(i18n, value)}
          </TabsTrigger>
        ))}
      </TabsList>

      <TabsContent value="templates" layout="stack">
        {activeSubtab === "templates" ? (
          <Stack component="section">
            <SettingsDetailHeader
              title={i18n.t("admin.pdf-export.tab.templates")}
              description={i18n.t(
                "admin.pdf-export.tab.templates.description",
              )}
              headingLevel={2}
              divider={false}
            />
            <PdfTemplatesTab />
          </Stack>
        ) : null}
      </TabsContent>

      <TabsContent value="workspaces" layout="stack">
        {activeSubtab === "workspaces" ? (
          <Stack component="section">
            <SettingsDetailHeader
              title={i18n.t("admin.pdf-export.tab.workspaces")}
              description={i18n.t(
                "admin.pdf-export.tab.workspaces.description",
              )}
              headingLevel={2}
              divider={false}
            />
            <PdfWorkspacesTab />
          </Stack>
        ) : null}
      </TabsContent>
    </Tabs>
  );
}
