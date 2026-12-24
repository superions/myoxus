import { UserFriendlyError } from "@myoxus/error";
import {
  backoffRetry,
  effect,
  exhaustMapWithTrailing,
  fromPromise,
  LiveData,
  OnEvent,
  Service,
} from "@myoxus/infra";
import {
  catchError,
  EMPTY,
  groupBy,
  map,
  merge,
  mergeMap,
  Observable,
} from "rxjs";

import { DocumentLifecycleStore } from "../../doc/stores/document-lifecycle";
import { ApplicationFocused } from "../../lifecycle";
import type { WorkspaceService } from "../../workspace";
import type {
  DocPermissionActions,
  GuardStore,
  WorkspacePermissionActions,
} from "../stores/guard";

/** Coalesce burst workspace-permission revalidations across mounted list/header controls. */
const WORKSPACE_PERMISSION_REVALIDATE_COALESCE_MS = 2_000;

function isAuthenticationRequiredError(err: unknown): boolean {
  const friendly = UserFriendlyError.fromAny(err);
  return friendly.status === 401 || friendly.is("AUTHENTICATION_REQUIRED");
}

function isAuthoritativeDocPermissionDenial(
  err: unknown,
  lifecycleState?: string,
): boolean {
  if (lifecycleState === "not-found") {
    return true;
  }
  if (
    err instanceof Error &&
    err.message === "Document permissions unavailable"
  ) {
    return true;
  }
  const friendly = UserFriendlyError.fromAny(err);
  return (
    friendly.status === 403 ||
    friendly.status === 404 ||
    friendly.is("ACCESS_DENIED") ||
    friendly.is("SPACE_ACCESS_DENIED") ||
    friendly.is("DOC_NOT_FOUND") ||
    friendly.is("NOT_FOUND")
  );
}

function isRetryableDocPermissionError(
  err: unknown,
  lifecycleState?: string,
): boolean {
  if (
    isAuthenticationRequiredError(err) ||
    isAuthoritativeDocPermissionDenial(err, lifecycleState)
  ) {
    return false;
  }
  if (
    err instanceof Error &&
    (err.message === "Document permission account changed" ||
      err.message === "Document lifecycle is not available")
  ) {
    return false;
  }
  const friendly = UserFriendlyError.fromAny(err);
  if (friendly.is("REQUEST_ABORTED")) {
    return false;
  }
  return true;
}

@OnEvent(ApplicationFocused, (service) => service.revalidateDesktopDocuments)
export class GuardService extends Service {
  constructor(
    private readonly guardStore: GuardStore,
    private readonly workspaceService: WorkspaceService,
  ) {
    super();
  }

  private readonly workspacePermissions$ = new LiveData<
    Partial<Record<WorkspacePermissionActions, boolean>>
  >({});

  private readonly docPermissions$ = new LiveData<
    Record<string, Partial<Record<DocPermissionActions, boolean>>>
  >({});
  /** Invalidate derived reads when the existing confirmed permission projection changes. */
  readonly permissionChanges$ = merge(
    this.workspacePermissions$,
    this.docPermissions$,
  ).pipe(map(() => undefined));

  private indexedPermissionKeys = new Set<string>();
  private readonly observedDesktopDocs = new Map<string, number>();
  private workspacePermissionsFetchedAt = 0;

  private get documentLifecycle(): DocumentLifecycleStore | undefined {
    return this.framework.getOptional(DocumentLifecycleStore);
  }

  confirmDesktopPage(docId: string) {
    this.guardStore.confirmDesktopPage(docId);
  }

  hasConfirmedDesktopPage(docId: string) {
    return this.guardStore.hasConfirmedDesktopPage(docId);
  }

  revalidateDesktopDocuments() {
    for (const docId of this.observedDesktopDocs.keys()) {
      this.revalidateDocPermission(docId);
    }
  }

  /**
   * @example
   * ```ts
   * guardService.can$('Workspace_Properties_Update');
   * guardService.can$('Doc_Update', docId);
   * ```
   *
   * @returns LiveData<boolean | undefined> the value is undefined if the permission is loading
   */
  can$<T extends WorkspacePermissionActions | DocPermissionActions>(
    action: T,
    ...args: T extends DocPermissionActions ? [string] : []
  ): LiveData<boolean | undefined> {
    if (this.workspaceService.workspace.flavour === "local") {
      // Local workspaces have no server capability projection. Preserve their
      // offline editing contract explicitly instead of inferring it from a
      // cloud role.
      return new LiveData<boolean | undefined>(true);
    }

    const docId = args[0];
    return LiveData.from(
      new Observable((subscriber) => {
        let prev: boolean | undefined = undefined;

        const emitPermission = (
          permissions: Partial<
            Record<WorkspacePermissionActions | DocPermissionActions, boolean>
          >,
        ) => {
          const current = permissions[action] ?? undefined;
          if (current !== prev) {
            prev = current;
            subscriber.next(current);
          }
        };
        const desktopDoc = BUILD_CONFIG.isElectron && !!docId;
        if (desktopDoc) {
          this.observedDesktopDocs.set(
            docId,
            (this.observedDesktopDocs.get(docId) ?? 0) + 1,
          );
        }
        // Electron observes the one persisted projection, so account changes
        // and newer responses in another window cannot leave a RAM grant alive.
        // Browser Web retains its online-only permission path.
        const subscription = desktopDoc
          ? this.guardStore
              .watchConfirmedDocPermissions(docId)
              .subscribe(emitPermission)
          : docId
            ? this.docPermissions$.subscribe((permissions) => {
                emitPermission(permissions[docId] ?? {});
              })
            : this.workspacePermissions$.subscribe(emitPermission);

        return () => {
          subscription.unsubscribe();
          if (desktopDoc) {
            const count = (this.observedDesktopDocs.get(docId) ?? 1) - 1;
            if (count) this.observedDesktopDocs.set(docId, count);
            else this.observedDesktopDocs.delete(docId);
          }
        };
      }),
      undefined,
    );
  }

  async can<T extends WorkspacePermissionActions | DocPermissionActions>(
    action: T,
    ...args: T extends DocPermissionActions ? [string] : []
  ): Promise<boolean> {
    const docId = args[0];

    if (this.workspaceService.workspace.flavour === "local") {
      return true;
    }

    const permissions = await (
      docId ? this.loadDocPermission(docId) : this.loadWorkspacePermission()
    ).catch((error: unknown) => {
      if (
        BUILD_CONFIG.isElectron &&
        docId &&
        UserFriendlyError.fromAny(error).isNetworkError()
      ) {
        return this.guardStore.getConfirmedDocPermissions(docId);
      }
      throw error;
    });

    return permissions[action as keyof typeof permissions] ?? false;
  }

  revalidateCan<T extends WorkspacePermissionActions | DocPermissionActions>(
    _action: T,
    ...args: T extends DocPermissionActions ? [string] : []
  ) {
    if (this.workspaceService.workspace.flavour === "local") {
      return;
    }

    const docId = args[0];
    // revalidate permission
    if (docId) {
      this.revalidateDocPermission(docId);
    } else {
      if (
        Date.now() - this.workspacePermissionsFetchedAt <
          WORKSPACE_PERMISSION_REVALIDATE_COALESCE_MS &&
        Object.keys(this.workspacePermissions$.value).length > 0
      ) {
        return;
      }
      this.revalidateWorkspacePermission();
    }
  }

  revalidateWorkspacePermissionIfMissing(action: WorkspacePermissionActions) {
    if (this.workspaceService.workspace.flavour === "local") {
      return;
    }
    if (this.workspacePermissions$.value[action] !== undefined) {
      return;
    }
    this.revalidateWorkspacePermission();
  }

  revalidateDocPermissionIfMissing(
    action: DocPermissionActions,
    docId: string,
  ) {
    if (this.workspaceService.workspace.flavour === "local") {
      return;
    }
    if (
      !BUILD_CONFIG.isElectron &&
      this.docPermissions$.value[docId]?.[action] !== undefined
    ) {
      return;
    }
    this.revalidateDocPermission(docId);
  }

  /** Prime list-only permissions from the actor-filtered metadata index. */
  primeIndexedDocPermissions(
    rows: ReadonlyArray<{
      docId: string;
      externalId?: string | null;
      canPublish: boolean;
    }>,
  ) {
    const nextKeys = new Set<string>();
    const next = { ...this.docPermissions$.value };
    for (const row of rows) {
      for (const key of new Set([row.docId, row.externalId ?? row.docId])) {
        nextKeys.add(key);
        // The index response is the newest server projection for this action.
        // A prior full permission read must not keep a stale publish grant.
        next[key] = { ...next[key], Doc_Publish: row.canPublish };
      }
    }
    for (const key of this.indexedPermissionKeys) {
      if (nextKeys.has(key)) continue;
      const { Doc_Publish: _removed, ...remaining } = next[key] ?? {};
      if (Object.keys(remaining).length === 0) delete next[key];
      else next[key] = remaining;
    }
    this.indexedPermissionKeys = nextKeys;
    this.docPermissions$.next(next);
  }

  private readonly revalidateWorkspacePermission = effect(
    exhaustMapWithTrailing(() =>
      fromPromise(() => this.loadWorkspacePermission()).pipe(
        backoffRetry({
          count: 4,
          delay: 300,
          maxDelay: 5_000,
          when: (err) => isRetryableDocPermissionError(err),
        }),
        catchError(() => EMPTY),
      ),
    ),
  );

  private readonly revalidateDocPermission = effect(
    groupBy((docId: string) => docId),
    mergeMap((doc$) =>
      doc$.pipe(
        // Use `exhaustMapWithTrailing` so a revalidation triggered after a
        // transient failure is not dropped, and bound retries so absent/denied
        // documents cannot loop forever.
        exhaustMapWithTrailing((docId: string) =>
          fromPromise((signal) => this.loadDocPermission(docId, signal)).pipe(
            backoffRetry({
              count: 3,
              delay: 300,
              maxDelay: 3_000,
              when: (err) =>
                isRetryableDocPermissionError(
                  err,
                  this.documentLifecycle?.state(docId),
                ),
            }),
            catchError((cause) => {
              if (!BUILD_CONFIG.isElectron) {
                const isLocalCreatePending = Boolean(
                  this.documentLifecycle?.isLocalCreatePending(docId),
                );
                // Mirror Electron's fail-closed denial projection on Browser Web
                // strictly for authoritative server denials or absent documents
                // (`doc: null`), clearing any prior grants so `useGuard` resolves
                // to `false` instead of hanging indefinitely in `undefined`.
                // Transient 5xx/429/network/abort errors leave permissions unset
                // so a later revalidation can still succeed.
                if (
                  !isLocalCreatePending &&
                  isAuthoritativeDocPermissionDenial(
                    cause,
                    this.documentLifecycle?.state(docId),
                  )
                ) {
                  this.docPermissions$.next({
                    ...this.docPermissions$.value,
                    [docId]: {
                      Doc_Read: false,
                      Doc_Update: false,
                    },
                  });
                }
              }
              return EMPTY;
            }),
          ),
        ),
      ),
    ),
  );

  private readonly loadWorkspacePermission = async () => {
    if (this.workspaceService.workspace.openOptions.isSharedMode) {
      const permissions = {} as Record<WorkspacePermissionActions, boolean>;
      this.workspacePermissions$.next(permissions);
      this.workspacePermissionsFetchedAt = Date.now();
      return permissions;
    }
    const permissions = await this.guardStore.getWorkspacePermissions();
    this.workspacePermissions$.next(permissions);
    this.workspacePermissionsFetchedAt = Date.now();
    return permissions;
  };

  private readonly loadDocPermission = async (
    docId: string,
    signal?: AbortSignal,
  ) => {
    if (this.workspaceService.workspace.openOptions.isSharedMode) {
      const permissions = {} as Record<DocPermissionActions, boolean>;
      this.docPermissions$.next({
        ...this.docPermissions$.value,
        [docId]: permissions,
      });
      return permissions;
    }
    // Wait for a locally initiated document create to finish its initial leaf
    // push and registration before querying `getDocRolePermissions`; querying
    // earlier hits a guaranteed `doc = NULL` race and (on Electron) would
    // persist a false-deny cache entry.
    const lifecycle = this.documentLifecycle;
    if (lifecycle?.isLocalCreatePending(docId)) {
      await lifecycle.waitUntilAvailable(docId, signal);
    }
    const permissions = await this.guardStore.getDocPermissions(docId);
    if (!BUILD_CONFIG.isElectron) {
      this.docPermissions$.next({
        ...this.docPermissions$.value,
        [docId]: permissions,
      });
    }
    return permissions;
  };

  override dispose() {
    this.revalidateWorkspacePermission.unsubscribe();
    this.revalidateDocPermission.unsubscribe();
    this.indexedPermissionKeys.clear();
    super.dispose();
  }
}
