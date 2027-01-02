import { type Framework } from "@myoxus/infra";

import { WorkspaceDBService } from "../db";
import { WorkspaceScope } from "../workspace";
import { FolderNode } from "./entities/folder-node";
import { FolderTree } from "./entities/folder-tree";
import { OrganizeService } from "./services/organize";
import { FolderStore } from "./stores/folder";

export type { FolderNode } from "./entities/folder-node";
export {
  classifyFolderDropFile,
  expandFolderBranchInSidebar,
  extractDroppedFilesFromDataTransfer,
  extractDroppedFilesFromExternalSource,
  isCloudOnlyFolderDropKind,
  isExternalFileDragTypes,
  linkDocIdsIntoFolder,
  type ExtractedDroppedFiles,
  type FolderDropFileKind,
} from "./folder-file-drop";
export {
  OrganizeService,
  type FolderFileDropProgress,
} from "./services/organize";
export type { FolderLinkType } from "./types";
export { useFolderFileDrop } from "./use-folder-file-drop";

export function configureOrganizeModule(framework: Framework) {
  framework
    .scope(WorkspaceScope)
    .service(OrganizeService)
    .entity(FolderTree, [FolderStore])
    .entity(FolderNode, [FolderStore])
    .store(FolderStore, [WorkspaceDBService]);
}
