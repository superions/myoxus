import type { useI18n } from "@myoxus/i18n";
import {
  CalendarClockIcon,
  DatabaseIcon,
  DatabaseTableViewIcon,
  EdgelessIcon,
  FileSpreadsheetIcon,
  FileTextIcon,
  ImportIcon,
  JournalIcon,
  PageIcon,
  PlusIcon,
} from "@myoxus/icons/react";
import { track } from "@myoxus/track";
import type { DocMode } from "@virgultum/editor/model";

import type { useNavigateHelper } from "../components/hooks/use-navigate-helper";
import type { usePageHelper } from "../editor/virgultum/page-list/utils";
import type { GlobalDialogService } from "../modules/dialogs";
import { registerMyoxusCommand } from "./registry";

export const CURATED_WORKSPACE_COMMAND_IDS = [
  "myoxus:new-page",
  "myoxus:new-text-doc",
  "myoxus:new-edgeless-page",
  "myoxus:new-workbook",
  "myoxus:today-journal",
  "myoxus:schedule-meeting",
  "myoxus:new-database",
  "myoxus:new-project",
  "myoxus:import-workspace",
] as const;

export function registerMyoxusCreationCommands({
  canCreateDatabase,
  canCreateDocument,
  canCreateTextDoc = false,
  canCreateWorkbook = false,
  canScheduleMeeting = false,
  createTextDoc,
  createWorkbook,
  pageHelper,
  t,
  globalDialogService,
  openDatabaseCreation,
  openMeetingScheduling,
  openProjectCreation,
  openTodayJournal,
  jumpToPage,
}: {
  canCreateDatabase: boolean;
  canCreateDocument: boolean;
  canCreateTextDoc?: boolean;
  canCreateWorkbook?: boolean;
  canScheduleMeeting?: boolean;
  createTextDoc?: () => Promise<boolean>;
  createWorkbook?: () => Promise<boolean>;
  t: ReturnType<typeof useI18n>;
  pageHelper: ReturnType<typeof usePageHelper>;
  globalDialogService: GlobalDialogService;
  openDatabaseCreation: () => void;
  openMeetingScheduling?: () => void;
  openProjectCreation: () => void;
  openTodayJournal: () => void;
  jumpToPage: ReturnType<typeof useNavigateHelper>["jumpToPage"];
}) {
  const unsubs: Array<() => void> = [];
  unsubs.push(
    registerMyoxusCommand({
      id: "myoxus:new-page",
      category: "myoxus:creation",
      label: t["New Page"](),
      icon: <PageIcon />,
      preconditionStrategy: () => canCreateDocument,
      keyBinding: BUILD_CONFIG.isElectron
        ? {
            binding: "$mod+N",
            skipRegister: true,
          }
        : undefined,
      run() {
        track.$.cmdk.creation.createDoc({ mode: "page" });

        pageHelper.createPage("page" as DocMode);
      },
    }),
  );

  unsubs.push(
    registerMyoxusCommand({
      id: "myoxus:new-text-doc",
      category: "myoxus:creation",
      icon: <FileTextIcon />,
      label: t["com.myoxus.text-doc.new"](),
      preconditionStrategy: () => Boolean(canCreateTextDoc && createTextDoc),
      run() {
        void createTextDoc?.();
      },
    }),
  );

  unsubs.push(
    registerMyoxusCommand({
      id: "myoxus:new-edgeless-page",
      category: "myoxus:creation",
      icon: <EdgelessIcon />,
      label: t["com.myoxus.cmdk.new-edgeless-page"](),
      preconditionStrategy: () => canCreateDocument,
      run() {
        track.$.cmdk.creation.createDoc({
          mode: "edgeless",
        });

        pageHelper.createEdgeless();
      },
    }),
  );

  unsubs.push(
    registerMyoxusCommand({
      id: "myoxus:new-workbook",
      category: "myoxus:creation",
      icon: <FileSpreadsheetIcon />,
      label: t["com.myoxus.workbook.new"](),
      preconditionStrategy: () => Boolean(canCreateWorkbook && createWorkbook),
      run() {
        void createWorkbook?.();
      },
    }),
  );

  unsubs.push(
    registerMyoxusCommand({
      id: "myoxus:today-journal",
      category: "myoxus:creation",
      icon: <JournalIcon />,
      label: t["com.myoxus.command-center.today-journal"](),
      keyBinding: "Alt+KeyD",
      preconditionStrategy: () => canCreateDocument,
      run: openTodayJournal,
    }),
  );

  unsubs.push(
    registerMyoxusCommand({
      id: "myoxus:schedule-meeting",
      category: "myoxus:creation",
      icon: <CalendarClockIcon />,
      label: t["com.myoxus.cmdk.schedule-meeting"](),
      preconditionStrategy: () =>
        Boolean(canScheduleMeeting && openMeetingScheduling),
      run: () => openMeetingScheduling?.(),
    }),
  );

  unsubs.push(
    registerMyoxusCommand({
      id: "myoxus:new-database",
      category: "myoxus:creation",
      icon: <DatabaseTableViewIcon />,
      label: t["com.myoxus.database.create.database"](),
      preconditionStrategy: () => canCreateDatabase,
      run: openDatabaseCreation,
    }),
  );

  unsubs.push(
    registerMyoxusCommand({
      id: "myoxus:new-project",
      category: "myoxus:creation",
      icon: <DatabaseIcon />,
      label: t["com.myoxus.database.create.project"](),
      preconditionStrategy: () => canCreateDatabase,
      run: openProjectCreation,
    }),
  );

  unsubs.push(
    registerMyoxusCommand({
      id: "myoxus:new-workspace",
      category: "myoxus:creation",
      icon: <PlusIcon />,
      label: t["com.myoxus.cmdk.new-workspace"](),
      run() {
        track.$.cmdk.workspace.createWorkspace();

        globalDialogService.open("create-workspace", {}, (payload) => {
          if (payload)
            jumpToPage(payload.metadata.id, payload.defaultDocId ?? "home");
        });
      },
    }),
  );
  unsubs.push(
    registerMyoxusCommand({
      id: "myoxus:import-workspace",
      category: "myoxus:creation",
      icon: <ImportIcon />,
      label: t["com.myoxus.cmdk.import-workspace"](),
      run() {
        track.$.cmdk.workspace.createWorkspace({
          control: "import",
        });

        globalDialogService.open("import-workspace", undefined);
      },
    }),
  );

  return () => {
    unsubs.forEach((unsub) => unsub());
  };
}
