import { type Framework } from "@myoxus/infra";

import { DocScope, DocService, DocsService } from "../doc";
import { DefaultServerService, WorkspaceServerService } from "../server";
import {
  TemplateDocService,
  TemplateApplicationService,
} from "../template-doc";
import { WorkspaceScope } from "../workspace";
import { JournalService } from "./services/journal";
import { JournalDocService } from "./services/journal-doc";
import { JournalStore } from "./store/journal";

export { formatLocalizedJournalWeekday } from "./format-journal-weekday";
export {
  JOURNAL_DATE_FORMAT,
  JournalService,
  type MaybeDate,
} from "./services/journal";
export { JournalDocService } from "./services/journal-doc";
export { suggestJournalDate } from "./suggest-journal-date";

export function configureJournalModule(framework: Framework) {
  framework
    .scope(WorkspaceScope)
    .service(JournalService, [
      JournalStore,
      DocsService,
      TemplateDocService,
      TemplateApplicationService,
      WorkspaceServerService,
      DefaultServerService,
    ])
    .store(JournalStore, [DocsService])
    .scope(DocScope)
    .service(JournalDocService, [DocService, JournalService]);
}
