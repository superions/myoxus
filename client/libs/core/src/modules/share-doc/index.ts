export { ShareInfo } from "./entities/share-info";
export { ShareDocsListService } from "./services/share-docs-list";
export {
  ShareInfoManagerService,
  ShareInfoService,
  useShareInfo,
} from "./services/share-info";

import { type Framework } from "@myoxus/infra";

import { DocScope, DocService } from "../doc";
import { WorkspaceServerService } from "../server";
import {
  WorkspaceLocalCache,
  WorkspaceScope,
  WorkspaceService,
} from "../workspace";
import { ShareDocsList } from "./entities/share-docs-list";
import { ShareInfo } from "./entities/share-info";
import { ShareDocsListService } from "./services/share-docs-list";
import {
  ShareInfoManagerService,
  ShareInfoService,
} from "./services/share-info";
import { ShareStore } from "./stores/share";
import { ShareDocsStore } from "./stores/share-docs";

export function configureShareDocsModule(framework: Framework) {
  framework
    .scope(WorkspaceScope)
    .service(ShareDocsListService, [WorkspaceService])
    .store(ShareDocsStore, [WorkspaceServerService])
    .entity(ShareDocsList, [
      WorkspaceService,
      ShareDocsStore,
      WorkspaceLocalCache,
    ])
    .store(ShareStore, [WorkspaceServerService])
    .entity(ShareInfo, [WorkspaceService, ShareStore, ShareDocsListService])
    .service(ShareInfoManagerService)
    .scope(DocScope)
    .service(ShareInfoService, [ShareInfoManagerService, DocService]);
}
