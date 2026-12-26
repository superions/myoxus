import {
  formatLocalizedJournalWeekday,
  JournalService,
} from "@myoxus/core/modules/journal";
import { i18nTime, useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import { Group, JournalDocumentDayTag, MyoxusTitle } from "@myoxus/ui-facade";
import type { Store } from "@virgultum/editor/store";

export { formatLocalizedJournalWeekday };

export const VirgultumEditorJournalDocTitle = ({ page }: { page: Store }) => {
  const journalService = useService(JournalService);
  const journalDateStr = useLiveData(journalService.journalDate$(page.id));

  return <VirgultumEditorJournalDocTitleUI date={journalDateStr} />;
};

export const VirgultumEditorJournalDocTitleUI = ({
  date: dateStr,
  overrideClassName,
}: {
  date?: string;
  /** Optional class override when rendering outside the document title row or Edgeless note header. */
  overrideClassName?: string;
}) => {
  const t = useI18n();
  const localizedJournalDate = dateStr
    ? i18nTime(dateStr, {
        absolute: { accuracy: "day" },
      })
    : "";
  const weekday = formatLocalizedJournalWeekday(dateStr, t.language);

  return (
    <Group
      align="baseline"
      className={overrideClassName ?? "doc-title-container"}
      data-testid="journal-title"
      gap="xs"
      wrap="nowrap"
    >
      <MyoxusTitle order={1} typographySlot="page-title" data-testid="date">
        {localizedJournalDate}
      </MyoxusTitle>
      {weekday ? (
        <JournalDocumentDayTag>{weekday}</JournalDocumentDayTag>
      ) : null}
    </Group>
  );
};
