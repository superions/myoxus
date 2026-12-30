import { DocRole, type GetPageGrantedUsersListQuery } from "@myoxus/graphql";
import {
  catchErrorInto,
  effect,
  Entity,
  fromPromise,
  LiveData,
  ObjectPool,
  onComplete,
  onStart,
  type RcRef,
  Service,
  smartRetry,
  useService,
  useServiceOptional,
} from "@myoxus/infra";
import { useEffect, useState } from "react";
import { EMPTY, exhaustMap, tap } from "rxjs";

import type { DocService } from "../../doc";
import type { WorkspaceService } from "../../workspace";
import type { DocGrantedUsersStore } from "../stores/doc-granted-users";

export type GrantedUser = NonNullable<
  NonNullable<GetPageGrantedUsersListQuery["workspace"]>["doc"]
>["grantedUsersList"]["edges"][number]["node"];

export interface DocGrantedUsersController {
  readonly PAGE_SIZE: number;
  readonly nextCursor$: LiveData<string | undefined>;
  readonly hasMore$: LiveData<boolean>;
  readonly grantedUserCount$: LiveData<number>;
  readonly grantedUsers$: LiveData<GrantedUser[]>;
  readonly isLoading$: LiveData<boolean>;
  readonly error$: LiveData<any>;
  loadMore: (() => void) & { reset?: () => void };
  reset(): void;
  grantUsersRole(userIds: string[], role: DocRole): Promise<void>;
  revokeUsersRole(userId: string): Promise<void>;
  updateUserRole(userId: string, role: DocRole): Promise<unknown>;
  updateDocDefaultRole(role: DocRole): Promise<unknown>;
}

/**
 * Workspace-scoped, `docId`-keyed collaborator ACL controller so non-Virgultum
 * documents outside `DocScope` share identical invite/role/default-role flows.
 */
export class DocGrantedUsers
  extends Entity<{ docId: string }>
  implements DocGrantedUsersController
{
  constructor(
    private readonly store: DocGrantedUsersStore,
    private readonly workspaceService: WorkspaceService,
  ) {
    super();
  }

  readonly PAGE_SIZE = 8;

  nextCursor$ = new LiveData<string | undefined>(undefined);
  hasMore$ = new LiveData(true);
  grantedUserCount$ = new LiveData(0);
  grantedUsers$ = new LiveData<GrantedUser[]>([]);
  isLoading$ = new LiveData(false);
  error$ = new LiveData<any>(null);

  readonly loadMore = effect(
    exhaustMap(() => {
      if (!this.hasMore$.value) {
        return EMPTY;
      }
      return fromPromise(async (signal) => {
        return await this.store.fetchDocGrantedUsersList(
          this.workspaceService.workspace.id,
          this.props.docId,
          {
            first: this.PAGE_SIZE,
            after: this.nextCursor$.value,
          },
          signal,
        );
      }).pipe(
        tap(({ edges, pageInfo, totalCount }) => {
          this.grantedUsers$.next([
            ...this.grantedUsers$.value,
            ...edges.map((edge) => edge.node),
          ]);

          this.grantedUserCount$.next(totalCount);
          this.hasMore$.next(pageInfo.hasNextPage);
          this.nextCursor$.next(pageInfo.endCursor ?? undefined);
        }),
        smartRetry(),
        catchErrorInto(this.error$),
        onStart(() => {
          this.isLoading$.setValue(true);
        }),
        onComplete(() => this.isLoading$.setValue(false)),
      );
    }),
  );

  reset() {
    this.grantedUsers$.setValue([]);
    this.grantedUserCount$.setValue(0);
    this.hasMore$.setValue(true);
    this.nextCursor$.setValue(undefined);
    this.isLoading$.setValue(false);
    this.error$.setValue(null);
    this.loadMore.reset();
  }

  async grantUsersRole(userIds: string[], role: DocRole) {
    await this.store.grantDocUserRoles({
      externalDocId: this.props.docId,
      workspaceId: this.workspaceService.workspace.id,
      userIds,
      role,
    });
    this.grantedUsers$.next(
      this.grantedUsers$.value.map((user) => {
        if (userIds.includes(user.user.id)) {
          return { ...user, role };
        }
        return user;
      }),
    );
  }

  async revokeUsersRole(userId: string) {
    await this.store.revokeDocUserRoles(
      this.workspaceService.workspace.id,
      this.props.docId,
      userId,
    );
    this.grantedUsers$.next(
      this.grantedUsers$.value.filter((user) => user.user.id !== userId),
    );
    if (this.grantedUserCount$.value > 0) {
      this.grantedUserCount$.next(this.grantedUserCount$.value - 1);
    }
  }

  async updateUserRole(userId: string, role: DocRole) {
    const res = await this.store.updateDocUserRole(
      this.workspaceService.workspace.id,
      this.props.docId,
      userId,
      role,
    );
    if (res) {
      if (role === DocRole.Owner) {
        this.reset();
        this.loadMore();
        return res;
      }
      this.grantedUsers$.next(
        this.grantedUsers$.value.map((user) => {
          if (user.user.id === userId) {
            return { ...user, role };
          }
          return user;
        }),
      );
    }

    return res;
  }

  async updateDocDefaultRole(role: DocRole) {
    return await this.store.updateDocDefaultRole({
      externalDocId: this.props.docId,
      workspaceId: this.workspaceService.workspace.id,
      role,
    });
  }

  override dispose(): void {
    this.loadMore.unsubscribe();
    super.dispose();
  }
}

export class DocGrantedUsersManagerService extends Service {
  private readonly pool = new ObjectPool<string, DocGrantedUsers>({
    onDelete: (entity) => {
      entity.dispose();
    },
  });

  get(docId: string): RcRef<DocGrantedUsers> {
    const existing = this.pool.get(docId);
    if (existing) {
      return existing;
    }
    return this.pool.put(
      docId,
      this.framework.createEntity(DocGrantedUsers, { docId }),
    );
  }

  override dispose(): void {
    if (this.pool.timeoutToGc) {
      clearTimeout(this.pool.timeoutToGc);
      this.pool.timeoutToGc = null;
    }
    for (const { obj } of this.pool.objects.values()) {
      obj.dispose();
    }
    this.pool.objects.clear();
    super.dispose();
  }
}

/**
 * Thin `DocScope` facade delegating to `DocGrantedUsersManagerService` so
 * existing `DocScope` consumers (including `AtMenuConfigService`) remain intact.
 */
export class DocGrantedUsersService
  extends Service
  implements DocGrantedUsersController
{
  private readonly ref: RcRef<DocGrantedUsers>;
  readonly docId: string;

  constructor(manager: DocGrantedUsersManagerService, docService: DocService) {
    super();
    this.docId = docService.doc.id;
    this.ref = manager.get(this.docId);
  }

  get PAGE_SIZE() {
    return this.ref.obj.PAGE_SIZE;
  }

  get nextCursor$() {
    return this.ref.obj.nextCursor$;
  }

  get hasMore$() {
    return this.ref.obj.hasMore$;
  }

  get grantedUserCount$() {
    return this.ref.obj.grantedUserCount$;
  }

  get grantedUsers$() {
    return this.ref.obj.grantedUsers$;
  }

  get isLoading$() {
    return this.ref.obj.isLoading$;
  }

  get error$() {
    return this.ref.obj.error$;
  }

  get loadMore() {
    return this.ref.obj.loadMore;
  }

  reset() {
    this.ref.obj.reset();
  }

  grantUsersRole(userIds: string[], role: DocRole) {
    return this.ref.obj.grantUsersRole(userIds, role);
  }

  revokeUsersRole(userId: string) {
    return this.ref.obj.revokeUsersRole(userId);
  }

  updateUserRole(userId: string, role: DocRole) {
    return this.ref.obj.updateUserRole(userId, role);
  }

  updateDocDefaultRole(role: DocRole) {
    return this.ref.obj.updateDocDefaultRole(role);
  }

  override dispose(): void {
    this.ref.release();
    super.dispose();
  }
}

function useOptionalLegacyDocGrantedUsers():
  DocGrantedUsersService | undefined {
  try {
    return useService(DocGrantedUsersService);
  } catch {
    return undefined;
  }
}

/**
 * Resolves a `DocGrantedUsersController` from `DocScope` (when matching `docId`
 * or running under unit-test mocks) or `WorkspaceScope` `DocGrantedUsersManagerService`.
 */
export function useDocGrantedUsers(
  docId: string,
): DocGrantedUsersController | null {
  const manager = useServiceOptional(DocGrantedUsersManagerService);
  const legacyService = useOptionalLegacyDocGrantedUsers();
  const [managed, setManaged] = useState<DocGrantedUsers | null>(null);

  const useLegacy = Boolean(
    legacyService &&
    (!docId ||
      !manager ||
      legacyService.docId === undefined ||
      legacyService.docId === docId),
  );

  useEffect(() => {
    if (useLegacy || !manager || !docId) {
      setManaged(null);
      return;
    }
    const ref = manager.get(docId);
    setManaged(ref.obj);
    return () => {
      ref.release();
      setManaged(null);
    };
  }, [docId, manager, useLegacy]);

  if (useLegacy && legacyService) {
    return legacyService;
  }
  return managed;
}
