// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type AssistantAnswers,
  assistantAnswerPayload,
  assistantText,
  visibleAssistantAnswers,
} from "@myoxus/core/modules/database/presentation/values";
import {
  type DialogComponentProps,
  type GLOBAL_DIALOG_SCHEMA,
  GlobalDialogService,
} from "@myoxus/core/modules/dialogs";
import {
  AuthService,
  type Server,
  ServersService,
  UserPreferencesService,
} from "@myoxus/core/modules/server";
import {
  GlobalState,
  writeGlobalStateConfirmed,
} from "@myoxus/core/modules/storage";
import {
  type WorkspaceMetadata,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import { canUseLocalWorkspaces } from "@myoxus/core/modules/workspace/local-workspace-capability";
import { createOperationUuid } from "@myoxus/core/utils/uuid";
import * as GQL from "@myoxus/graphql";
import type {
  AssistantPackageFragmentFragment,
  WorkspaceCreationResultFragmentFragment,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { FormSelect } from "@myoxus/ui-facade";
import {
  type ComponentProps,
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import useSWR from "swr";

import {
  type SelectedWorkspaceSetupSubmission,
  WorkspaceCloudForm,
} from "./cloud-form";
import {
  EXPLORE_MYOXUS_PACKAGE_ID,
  isUnacceptedWorkspaceName,
  isWorkspaceCreationGone,
  normalizeSetupLocale,
  readWorkspaceCreationAttempt,
  saveWorkspaceCreationAttempt,
  type WorkspaceCreationAttempt,
  workspaceBaseReady,
  workspaceCreationAttemptKey,
  workspaceCreationReady,
  workspaceSetupInitialAnswers,
  workspaceSetupPending,
} from "./model";

const WORKSPACE_SETUP_POLL_INTERVAL_MS = 600;

export type WorkspaceTargetOption = { value: Server["id"]; label: string };

/** Builds selectable workspace target options gated by local runtime capability. */
export function buildWorkspaceTargetOptions(p: {
  servers: Server[];
  includeLocal: boolean;
  localLabel: string;
}): WorkspaceTargetOption[] {
  const remote = p.servers.map((s) => ({
    value: s.id,
    label: s.config$?.value?.serverName ?? s.id,
  }));
  return p.includeLocal
    ? [{ value: "local", label: p.localLabel }, ...remote]
    : remote;
}

function orderWorkspaceSetupDescriptors(
  packages: readonly AssistantPackageFragmentFragment[],
): AssistantPackageFragmentFragment[] {
  const starters = packages.filter(
    (item) =>
      !item.defaultFor.includes(GQL.AssistantContext.WorkspaceCreation) &&
      item.components[0]?.action.kind ===
        GQL.AssistantNativeActionKind.CreateWorkspace,
  );
  return [...starters].sort((left, right) => {
    const leftPriority = left.identity.id === EXPLORE_MYOXUS_PACKAGE_ID ? 0 : 1;
    const rightPriority =
      right.identity.id === EXPLORE_MYOXUS_PACKAGE_ID ? 0 : 1;
    return leftPriority - rightPriority;
  });
}

type SharedModalProps = ComponentProps<typeof UI.ConfirmModal>;

type RetainedState = {
  loading: boolean;
  invalid: boolean;
  attempt: WorkspaceCreationAttempt | undefined;
};

function LocalBranch(p: {
  modal: SharedModalProps;
  name: string;
  onNameChange: (value: string) => void;
  target: (disabled: boolean) => ReactNode;
  onCreated: (metadata: WorkspaceMetadata) => void;
}) {
  const t = useI18n();
  const workspaces = useService(WorkspacesService);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const completedRef = useRef<WorkspaceMetadata | undefined>(undefined);

  const submit = async () => {
    const trimmed = p.name.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    setFailed(false);
    try {
      const metadata =
        completedRef.current ??
        (await workspaces.create("local", undefined, {
          kind: "local-empty",
          name: trimmed,
          assistanceMode: GQL.AssistanceMode.Guided,
        }));
      completedRef.current = metadata;
      p.onCreated(metadata);
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
    }
  };

  return (
    <UI.ConfirmModal
      {...p.modal}
      persistent={busy}
      description={t["com.myoxus.nameWorkspace.description"]()}
      confirmText={t["com.myoxus.nameWorkspace.button.create"]()}
      cancelButtonOptions={{ disabled: busy }}
      confirmButtonOptions={{
        variant: "primary",
        loading: busy,
        disabled: !p.name.trim() || busy,
        "data-testid": "create-workspace-create-button",
      }}
      onConfirm={() => void submit()}
    >
      <UI.Stack gap="sm">
        <UI.Input
          autoFocus
          data-autofocus
          data-testid="create-workspace-input"
          label={t["com.myoxus.nameWorkspace.subtitle.workspace-name"]()}
          value={p.name}
          disabled={busy}
          maxLength={64}
          onChange={p.onNameChange}
        />
        {p.target(busy)}
        {failed && (
          <UI.Notice tone="error">
            {t["com.myoxus.create-workspace.error.message"]()}
          </UI.Notice>
        )}
      </UI.Stack>
    </UI.ConfirmModal>
  );
}

function CloudBranch({
  modal,
  server,
  actorId,
  initialStarterPackageId,
  name,
  onNameChange,
  target,
  onCreated,
}: {
  modal: SharedModalProps;
  server: Server;
  actorId: string;
  initialStarterPackageId?: string;
  name: string;
  onNameChange: (value: string) => void;
  target: (disabled: boolean) => ReactNode;
  onCreated: (metadata: WorkspaceMetadata, defaultDocId?: string) => void;
}) {
  const t = useI18n();
  const state = useService(GlobalState);
  const workspaces = useService(WorkspacesService);
  const storageKey = workspaceCreationAttemptKey(server.id, actorId);

  const [retained, setRetained] = useState<RetainedState>({
    loading: true,
    invalid: false,
    attempt: undefined,
  });
  const [outcome, setOutcome] =
    useState<WorkspaceCreationResultFragmentFragment | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const [selectedSetupId, setSelectedSetupId] = useState<string | null>(null);
  const [setupAnswers, setSetupAnswers] = useState<AssistantAnswers>({});

  const mountedRef = useRef(true);
  const ownerValidRef = useRef(true);
  const submittingRef = useRef(false);
  const outcomeGeneration = useRef(0);
  const initialStarterAppliedRef = useRef(false);
  const nameRef = useRef(name);
  nameRef.current = name;
  const attemptRef = useRef<WorkspaceCreationAttempt | undefined>(undefined);
  attemptRef.current = retained.attempt;

  const preferences = server.scope.get(UserPreferencesService);
  const setupLocale = normalizeSetupLocale(
    preferences.userPreferences$?.value?.effectiveValues?.locale ?? t.language,
  );

  const isOwner = useCallback(
    () =>
      mountedRef.current &&
      ownerValidRef.current &&
      server.scope.get(AuthService).session.account$.value?.id === actorId,
    [actorId, server],
  );

  const readOutcome = useCallback(
    async (attempt: WorkspaceCreationAttempt) => {
      const generation = ++outcomeGeneration.current;
      try {
        const res = await server.gql({
          query: GQL.workspaceCreationQuery,
          variables: { requestId: attempt.input.requestId },
        });
        if (
          !isOwner() ||
          generation !== outcomeGeneration.current ||
          res.currentUser?.id !== actorId
        ) {
          throw new Error("Foreign receipt owner");
        }
        const result = res.currentUser.workspaceCreation ?? null;
        if (
          result &&
          (result.requestId !== attempt.input.requestId ||
            result.projectSetup != null)
        ) {
          throw new Error("Workspace creation receipt mismatch");
        }
        setOutcome(result);
        return result;
      } catch (err) {
        if (
          isOwner() &&
          generation === outcomeGeneration.current &&
          isWorkspaceCreationGone(err)
        ) {
          const goneAttempt: WorkspaceCreationAttempt = {
            ...attempt,
            gone: true,
          };
          await saveWorkspaceCreationAttempt(
            state,
            storageKey,
            goneAttempt,
          ).catch(() => {});
          if (isOwner() && generation === outcomeGeneration.current) {
            setRetained({
              loading: false,
              invalid: false,
              attempt: goneAttempt,
            });
            setOutcome(null);
          }
        }
        throw err;
      }
    },
    [actorId, isOwner, server, state, storageKey],
  );

  useEffect(() => {
    mountedRef.current = true;
    ownerValidRef.current = true;
    let alive = true;
    const sub = server.scope
      .get(AuthService)
      .session.account$.subscribe((acc) => {
        if (acc?.id !== actorId) ownerValidRef.current = false;
      });
    void (async () => {
      try {
        const stored = await readWorkspaceCreationAttempt(state, storageKey);
        if (!alive || !isOwner()) return;
        setRetained({ loading: false, invalid: false, attempt: stored });
        if (stored && !stored.unaccepted && !stored.gone) {
          onNameChange(stored.input.name);
          try {
            await readOutcome(stored);
          } catch {
            if (alive && isOwner()) setFailed(true);
          }
        }
      } catch {
        if (alive && isOwner()) {
          setRetained({ loading: false, invalid: true, attempt: undefined });
          setFailed(true);
        }
      }
    })();
    return () => {
      alive = false;
      mountedRef.current = false;
      sub.unsubscribe();
    };
  }, [actorId, isOwner, onNameChange, readOutcome, server, state, storageKey]);

  const shouldLoadCatalog =
    (!retained.attempt || Boolean(retained.attempt.unaccepted)) &&
    !retained.invalid &&
    !retained.loading;

  const query = useSWR(
    shouldLoadCatalog
      ? ["workspace-assistant-packages", server.id, actorId]
      : null,
    async () => {
      const [catalog, assistance] = await Promise.all([
        server.gql({ query: GQL.workspaceAssistantPackagesQuery }),
        preferences.getAssistance(),
      ]);
      if (!isOwner() || catalog.currentUser?.id !== actorId) {
        throw new Error("Workspace creation owner changed");
      }
      const packages = catalog.currentUser.assistantPackages;
      return {
        descriptor: packages.find(
          (item) =>
            item.defaultFor.includes(GQL.AssistantContext.WorkspaceCreation) &&
            item.components[0]?.action.kind ===
              GQL.AssistantNativeActionKind.CreateWorkspace,
        ),
        setupDescriptors: orderWorkspaceSetupDescriptors(packages),
        assistance,
      };
    },
    {
      suspense: false,
      keepPreviousData: false,
      suppressErrorNotification: true,
    },
  );

  const descriptor = query.data?.descriptor;
  const setupDescriptors = useMemo(
    () => query.data?.setupDescriptors ?? [],
    [query.data?.setupDescriptors],
  );

  useEffect(() => {
    if (
      initialStarterAppliedRef.current ||
      !initialStarterPackageId ||
      setupDescriptors.length === 0
    ) {
      return;
    }
    const matched = setupDescriptors.find(
      (item) => item.identity.id === initialStarterPackageId,
    );
    initialStarterAppliedRef.current = true;
    if (!matched) return;
    setSelectedSetupId(matched.identity.id);
    setSetupAnswers(workspaceSetupInitialAnswers(matched, setupLocale));
    if (!nameRef.current.trim()) {
      onNameChange(assistantText(matched.name, t.language));
    }
  }, [
    initialStarterPackageId,
    onNameChange,
    setupDescriptors,
    setupLocale,
    t.language,
  ]);

  const handleSelectSetup = useCallback(
    (packageId: string | null) => {
      initialStarterAppliedRef.current = true;
      setSelectedSetupId(packageId);
      if (!packageId) {
        setSetupAnswers({});
        return;
      }
      const matched = setupDescriptors.find(
        (item) => item.identity.id === packageId,
      );
      if (matched) {
        setSetupAnswers(workspaceSetupInitialAnswers(matched, setupLocale));
      }
    },
    [setupDescriptors, setupLocale],
  );

  const frozen = Boolean(retained.attempt && !retained.attempt.unaccepted);
  const setupPending = workspaceSetupPending(outcome);
  const locked = busy || retained.loading || retained.invalid || setupPending;
  const sourceUnavailable = Boolean(query.error || (query.data && !descriptor));
  const nameError = retained.attempt?.unaccepted
    ? t["com.myoxus.workspace-content-operation.blocker.workspace-name"]()
    : undefined;

  const openOutcome = useCallback(
    async (result: WorkspaceCreationResultFragmentFragment) => {
      await workspaces.list.waitForRevalidation();
      if (!isOwner()) return;
      const metadata = workspaces.list.workspaces$.value.find(
        (item) => item.id === result.workspaceId && item.flavour === server.id,
      );
      if (!metadata) throw new Error("Workspace result unavailable");
      const defaultDocId =
        result.setup?.components.find(
          (component) => component.available && component.documentExternalId,
        )?.documentExternalId ?? undefined;
      onCreated({ ...metadata, creation: result }, defaultDocId);
      if (
        workspaceCreationReady(result) ||
        (workspaceBaseReady(result) && !workspaceSetupPending(result))
      ) {
        await writeGlobalStateConfirmed(state, storageKey, undefined);
      }
    },
    [isOwner, onCreated, server.id, state, storageKey, workspaces.list],
  );

  useEffect(() => {
    const attempt = retained.attempt;
    if (
      !frozen ||
      !attempt ||
      attempt.gone ||
      !workspaceSetupPending(outcome)
    ) {
      return;
    }
    let cancelled = false;
    const timer = setTimeout(() => {
      void (async () => {
        try {
          const next = await readOutcome(attempt);
          if (cancelled || !isOwner() || !next) return;
          if (workspaceCreationReady(next)) {
            await openOutcome(next);
          }
        } catch {
          if (!cancelled && isOwner()) setFailed(true);
        }
      })();
    }, WORKSPACE_SETUP_POLL_INTERVAL_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [frozen, isOwner, openOutcome, outcome, readOutcome, retained.attempt]);

  const runCreate = useCallback(
    async (attempt: WorkspaceCreationAttempt) => {
      const metadata = await workspaces.create(server.id, undefined, {
        kind: "cloud-empty",
        input: attempt.input,
      });
      if (!isOwner()) return;
      if (
        !metadata.creation ||
        metadata.creation.requestId !== attempt.input.requestId ||
        metadata.creation.workspaceId !== metadata.id ||
        metadata.creation.projectSetup != null
      ) {
        throw new Error("Workspace creation receipt mismatch");
      }
      outcomeGeneration.current += 1;
      setOutcome(metadata.creation);
      if (workspaceCreationReady(metadata.creation)) {
        await openOutcome(metadata.creation);
      } else if (
        !workspaceSetupPending(metadata.creation) &&
        !(metadata.creation.setup && workspaceBaseReady(metadata.creation))
      ) {
        setFailed(true);
      }
    },
    [isOwner, openOutcome, server.id, workspaces],
  );

  const handleRetrySetup = useCallback(async () => {
    const current = attemptRef.current;
    if (submittingRef.current || !current || !isOwner()) return;
    submittingRef.current = true;
    setBusy(true);
    setFailed(false);
    try {
      const res = await server.gql({
        query: GQL.retryWorkspaceCreationMutation,
        variables: { input: { requestId: current.input.requestId } },
      });
      if (!isOwner()) return;
      const result = res.retryWorkspaceCreation;
      if (
        !result ||
        result.requestId !== current.input.requestId ||
        result.projectSetup != null
      ) {
        throw new Error("Workspace creation receipt mismatch");
      }
      outcomeGeneration.current += 1;
      setOutcome(result);
      if (workspaceCreationReady(result)) {
        await openOutcome(result);
      }
    } catch {
      if (isOwner()) setFailed(true);
    } finally {
      submittingRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  }, [isOwner, openOutcome, server]);

  const handleStopSetup = useCallback(async () => {
    const current = attemptRef.current;
    if (submittingRef.current || !current || !isOwner()) return;
    submittingRef.current = true;
    setBusy(true);
    setFailed(false);
    try {
      const res = await server.gql({
        query: GQL.stopWorkspaceCreationMutation,
        variables: { input: { requestId: current.input.requestId } },
      });
      if (!isOwner()) return;
      const result = res.stopWorkspaceCreation;
      if (
        !result ||
        result.requestId !== current.input.requestId ||
        result.projectSetup != null
      ) {
        throw new Error("Workspace creation receipt mismatch");
      }
      outcomeGeneration.current += 1;
      setOutcome(result);
    } catch {
      if (isOwner()) setFailed(true);
    } finally {
      submittingRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  }, [isOwner, server]);

  const discardGone = async () => {
    if (submittingRef.current || !isOwner()) return;
    submittingRef.current = true;
    setBusy(true);
    setFailed(false);
    try {
      await writeGlobalStateConfirmed(state, storageKey, undefined);
      if (!isOwner()) return;
      outcomeGeneration.current += 1;
      setOutcome(null);
      setRetained({ loading: false, invalid: false, attempt: undefined });
    } catch {
      if (isOwner()) setFailed(true);
    } finally {
      submittingRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const handleSubmit = async (
    answers?: AssistantAnswers,
    selectedSetup?: SelectedWorkspaceSetupSubmission,
  ) => {
    if (submittingRef.current || locked || !isOwner()) return;
    submittingRef.current = true;
    setBusy(true);
    setFailed(false);
    try {
      const current = attemptRef.current;
      if (current && !current.unaccepted) {
        if (current.gone) {
          await writeGlobalStateConfirmed(state, storageKey, undefined);
          if (!isOwner()) return;
          outcomeGeneration.current += 1;
          setOutcome(null);
          setRetained({ loading: false, invalid: false, attempt: undefined });
          return;
        }
        const remote = outcome ?? (await readOutcome(current));
        if (!isOwner()) return;
        if (remote && workspaceCreationReady(remote)) {
          await openOutcome(remote);
        } else if (
          remote &&
          workspaceBaseReady(remote) &&
          !workspaceSetupPending(remote)
        ) {
          await openOutcome(remote);
        } else {
          await runCreate(current);
        }
        return;
      }

      if (!descriptor || !query.data || !answers) {
        throw new Error("Workspace creation source unavailable");
      }

      const setupInput: GQL.WorkspaceSetupInput | undefined = selectedSetup
        ? {
            package: selectedSetup.descriptor.identity,
            answers: assistantAnswerPayload(selectedSetup.answers),
            locale: setupLocale,
            clientVersion: 1,
          }
        : undefined;

      const prepRes = await server.gql({
        query: GQL.prepareWorkspaceAssistantQuery,
        variables: {
          input: {
            identity: descriptor.identity,
            answers: assistantAnswerPayload(
              visibleAssistantAnswers(descriptor, answers, false),
            ),
            ...(setupInput ? { setup: setupInput } : {}),
          },
        },
      });
      if (!isOwner() || prepRes.currentUser?.id !== actorId) {
        throw new Error("Workspace creation owner changed");
      }
      const plan = prepRes.currentUser.prepareWorkspaceAssistant;
      if (
        !plan ||
        plan.package.id !== descriptor.identity.id ||
        plan.package.version !== descriptor.identity.version ||
        plan.package.digest !== descriptor.identity.digest ||
        plan.project != null ||
        plan.initialContent !== GQL.WorkspaceInitialContent.Empty ||
        plan.assistanceMode !== query.data.assistance.interactiveMode ||
        (setupInput
          ? !plan.setup ||
            !plan.setup.executionAvailable ||
            plan.setup.package.id !== setupInput.package.id ||
            plan.setup.package.version !== setupInput.package.version ||
            plan.setup.package.digest !== setupInput.package.digest
          : plan.setup != null)
      ) {
        throw new Error("Prepared workspace plan mismatch");
      }

      const existing = await readWorkspaceCreationAttempt(state, storageKey);
      if (!isOwner()) return;
      if (existing && !existing.unaccepted) {
        setRetained({ loading: false, invalid: false, attempt: existing });
        const remote = await readOutcome(existing);
        if (!isOwner()) return;
        if (remote && workspaceCreationReady(remote)) {
          await openOutcome(remote);
        } else if (
          remote &&
          workspaceBaseReady(remote) &&
          !workspaceSetupPending(remote)
        ) {
          await openOutcome(remote);
        } else {
          await runCreate(existing);
        }
        return;
      }

      const nextAttempt: WorkspaceCreationAttempt = {
        input: {
          name: plan.name,
          initialContent: GQL.WorkspaceInitialContent.Empty,
          assistanceMode: plan.assistanceMode,
          requestId: existing?.input.requestId ?? createOperationUuid(),
          assistantConfirmation: {
            identity: plan.package,
            answers: assistantAnswerPayload(
              Object.fromEntries(
                plan.answers.map(({ input, value }) => [input, value]),
              ),
            ),
            planDigest: plan.planDigest,
          },
          ...(plan.setup
            ? {
                setup: {
                  package: plan.setup.package,
                  answers: assistantAnswerPayload(
                    Object.fromEntries(
                      plan.setup.answers.map(({ input, value }) => [
                        input,
                        value,
                      ]),
                    ),
                  ),
                  locale: plan.setup.locale,
                  clientVersion: plan.setup.clientVersion,
                },
              }
            : {}),
        },
      };

      await saveWorkspaceCreationAttempt(state, storageKey, nextAttempt);
      if (!isOwner()) return;
      attemptRef.current = nextAttempt;
      setRetained({ loading: false, invalid: false, attempt: nextAttempt });
      await runCreate(nextAttempt);
    } catch (err) {
      if (!isOwner()) return;
      const latest = attemptRef.current;
      if (
        latest &&
        (isUnacceptedWorkspaceName(err) || isWorkspaceCreationGone(err))
      ) {
        const updated: WorkspaceCreationAttempt = {
          ...latest,
          ...(isWorkspaceCreationGone(err)
            ? { gone: true }
            : { unaccepted: true }),
        };
        await saveWorkspaceCreationAttempt(state, storageKey, updated).catch(
          () => {},
        );
        if (isOwner()) {
          setRetained({ loading: false, invalid: false, attempt: updated });
          if (updated.gone) {
            setOutcome(null);
            setFailed(true);
          }
        }
      } else {
        setFailed(true);
      }
    } finally {
      submittingRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const setup = outcome?.setup;
  const setupReadyCount =
    setup?.components.filter((component) => component.available).length ?? 0;
  const setupTotalCount = setup?.components.length ?? 0;
  const setupStopped = setup?.status === GQL.ProjectSetupStatus.Stopped;
  const setupNeedsAttention = Boolean(
    setup && !workspaceCreationReady(outcome) && !setupPending && !setupStopped,
  );

  const notices = (
    <>
      {frozen && !setupPending && !setupStopped && !setupNeedsAttention ? (
        <UI.Notice tone="warning">
          {retained.attempt?.gone
            ? t["com.myoxus.create-workspace.gone"]()
            : t["com.myoxus.create-workspace.recovery"]()}
        </UI.Notice>
      ) : null}
      {setupPending && setup ? (
        <UI.Notice tone="info" data-testid="create-workspace-setup-progress">
          <UI.Stack gap="xs">
            <UI.MyoxusText>
              {t["com.myoxus.create-workspace.setup-progress"]({
                ready: String(setupReadyCount),
                total: String(setupTotalCount),
              })}
            </UI.MyoxusText>
            {setup.canStop ? (
              <UI.Group>
                <UI.Button
                  variant="secondary"
                  disabled={busy}
                  data-testid="create-workspace-stop-setup-button"
                  onClick={() => void handleStopSetup()}
                >
                  {t["com.myoxus.create-workspace.setup-stop"]()}
                </UI.Button>
              </UI.Group>
            ) : null}
          </UI.Stack>
        </UI.Notice>
      ) : null}
      {setupStopped && setup ? (
        <UI.Notice tone="warning" data-testid="create-workspace-setup-stopped">
          <UI.Stack gap="xs">
            <UI.MyoxusText>
              {t["com.myoxus.create-workspace.setup-stopped"]()}
            </UI.MyoxusText>
            {setup.canRetry ? (
              <UI.Group>
                <UI.Button
                  variant="secondary"
                  disabled={busy}
                  data-testid="create-workspace-retry-setup-button"
                  onClick={() => void handleRetrySetup()}
                >
                  {t["Retry"]()}
                </UI.Button>
              </UI.Group>
            ) : null}
          </UI.Stack>
        </UI.Notice>
      ) : null}
      {setupNeedsAttention && setup ? (
        <UI.Notice
          tone="error"
          data-testid="create-workspace-setup-unavailable"
        >
          <UI.Stack gap="xs">
            <UI.MyoxusText>
              {t["com.myoxus.create-workspace.setup-unavailable"]()}
            </UI.MyoxusText>
            {setup.canRetry ? (
              <UI.Group>
                <UI.Button
                  variant="secondary"
                  disabled={busy}
                  data-testid="create-workspace-retry-setup-button"
                  onClick={() => void handleRetrySetup()}
                >
                  {t["Retry"]()}
                </UI.Button>
              </UI.Group>
            ) : null}
          </UI.Stack>
        </UI.Notice>
      ) : null}
      {failed || retained.invalid || sourceUnavailable ? (
        <UI.Notice tone="error">
          <UI.Stack gap="xs">
            <UI.MyoxusText>
              {sourceUnavailable
                ? t["com.myoxus.create-workspace.source-unavailable"]()
                : t["com.myoxus.create-workspace.error.message"]()}
            </UI.MyoxusText>
            {sourceUnavailable ? (
              <UI.Button
                variant="secondary"
                disabled={busy}
                onClick={() => void query.mutate()}
              >
                {t["Retry"]()}
              </UI.Button>
            ) : null}
          </UI.Stack>
        </UI.Notice>
      ) : null}
    </>
  );

  const isGone = Boolean(retained.attempt?.gone);
  const canOpenOutcome = Boolean(
    frozen &&
    outcome &&
    (workspaceCreationReady(outcome) ||
      (workspaceBaseReady(outcome) && !setupPending)),
  );

  if (descriptor && query.data && !frozen) {
    return (
      <WorkspaceCloudForm
        descriptor={descriptor}
        setupDescriptors={setupDescriptors}
        selectedSetupId={selectedSetupId}
        onSelectSetup={handleSelectSetup}
        setupAnswers={setupAnswers}
        onSetupAnswersChange={setSetupAnswers}
        mode={query.data.assistance.interactiveMode}
        name={name}
        onNameChange={(val) => {
          onNameChange(val);
          if (retained.attempt?.unaccepted) {
            setRetained({
              loading: false,
              invalid: false,
              attempt: undefined,
            });
          }
        }}
        disabled={locked}
        target={target(locked)}
        nameError={nameError}
        onSubmit={(answers, selectedSetup) =>
          void handleSubmit(answers, selectedSetup)
        }
      >
        {(_answers, _validate, formNode) => (
          <UI.ConfirmModal
            {...modal}
            persistent={busy}
            description={t["com.myoxus.nameWorkspace.description"]()}
            confirmText={
              failed
                ? t["Retry"]()
                : t["com.myoxus.nameWorkspace.button.create"]()
            }
            cancelButtonOptions={{ disabled: busy }}
            confirmButtonOptions={{
              type: "submit",
              form: "create-workspace-form",
              variant: "primary",
              loading: busy || retained.loading || query.isLoading,
              disabled: locked || !name.trim(),
              "data-testid": "create-workspace-create-button",
            }}
          >
            <UI.Stack gap="sm">
              {formNode}
              {notices}
            </UI.Stack>
          </UI.ConfirmModal>
        )}
      </WorkspaceCloudForm>
    );
  }

  return (
    <UI.ConfirmModal
      {...modal}
      persistent={busy || setupPending}
      description={t["com.myoxus.nameWorkspace.description"]()}
      confirmText={
        isGone
          ? t["com.myoxus.create-workspace.discard-gone"]()
          : canOpenOutcome
            ? t["com.myoxus.workspace-import.open"]()
            : frozen || failed
              ? t["Retry"]()
              : t["com.myoxus.nameWorkspace.button.create"]()
      }
      cancelButtonOptions={{ disabled: busy || setupPending }}
      confirmButtonOptions={{
        variant: "primary",
        loading:
          busy ||
          setupPending ||
          retained.loading ||
          (!frozen && query.isLoading),
        disabled: locked || (!frozen && (!descriptor || Boolean(query.error))),
        "data-testid": canOpenOutcome
          ? "create-workspace-open-button"
          : "create-workspace-create-button",
      }}
      onConfirm={() => {
        if (isGone) void discardGone();
        else void handleSubmit();
      }}
    >
      <UI.Stack gap="sm">
        <form id="create-workspace-form" onSubmit={(e) => e.preventDefault()}>
          <UI.Stack gap="sm">
            <UI.Input
              autoFocus
              data-autofocus
              data-testid="create-workspace-input"
              label={t["com.myoxus.nameWorkspace.subtitle.workspace-name"]()}
              value={retained.attempt?.input.name ?? name}
              disabled={locked || frozen}
              maxLength={64}
              onChange={onNameChange}
            />
            {target(locked || frozen)}
          </UI.Stack>
        </form>
        {notices}
      </UI.Stack>
    </UI.ConfirmModal>
  );
}

/** Workspace creation dialog uniting target selection, auth gating, durable cloud creation, optional server starters, and local fallback. */
export function CreateWorkspaceDialog({
  close,
  serverId: initialServerId,
  initialStarterPackageId,
  ...props
}: DialogComponentProps<GLOBAL_DIALOG_SCHEMA["create-workspace"]>) {
  const t = useI18n();
  const serversService = useService(ServersService);
  const globalDialogs = useService(GlobalDialogService);
  const servers = useLiveData(serversService.servers$);
  const selectedDefault = useLiveData(serversService.selectedServerId$);

  const [open, setOpen] = useState(true);
  const [name, setName] = useState("");
  const [nameChecked, setNameChecked] = useState(false);

  const [serverId, setServerId] = useState<string>(() => {
    const candidate =
      initialServerId ?? selectedDefault ?? servers[0]?.id ?? "local";
    return candidate === "local" && !canUseLocalWorkspaces()
      ? (servers[0]?.id ?? selectedDefault ?? "")
      : candidate;
  });
  const activeId =
    serverId === "local" && !canUseLocalWorkspaces()
      ? (servers[0]?.id ?? "")
      : serverId;
  const activeServer = useLiveData(serversService.server$(activeId));
  const account = useLiveData(
    activeServer?.scope.get(AuthService).session.account$,
  );

  const modal: SharedModalProps = {
    ...props,
    open,
    closeOnConfirm: false,
    onOpenChange: setOpen,
    onExitTransitionEnd: () => {
      if (!open) close();
    },
    title: t["com.myoxus.nameWorkspace.title"](),
    cancelText: t["Cancel"](),
    closeButtonOptions: { "data-testid": "create-workspace-close-button" },
  };

  const options = useMemo(
    () =>
      buildWorkspaceTargetOptions({
        servers,
        includeLocal: canUseLocalWorkspaces(),
        localLabel: t["com.myoxus.workspaceList.workspaceListType.local"](),
      }),
    [servers, t],
  );
  const target = (disabled: boolean) =>
    options.length > 1 ? (
      <FormSelect
        data={options}
        data-testid="server-selector-trigger"
        label={t["com.myoxus.nameWorkspace.subtitle.workspace-type"]()}
        value={activeId}
        disabled={disabled}
        onChange={(next) => next && setServerId(next)}
      />
    ) : null;

  if (activeId === "local" && canUseLocalWorkspaces()) {
    return (
      <LocalBranch
        modal={modal}
        name={name}
        onNameChange={setName}
        target={target}
        onCreated={(metadata) => close({ metadata })}
      />
    );
  }

  if (activeServer && !account) {
    const openSignIn = () => {
      setNameChecked(true);
      if (!name.trim()) return;
      globalDialogs.open("sign-in", { server: activeServer.baseUrl });
    };
    const nameLabel = t["com.myoxus.nameWorkspace.subtitle.workspace-name"]();
    return (
      <UI.ConfirmModal
        {...modal}
        description={t["com.myoxus.nameWorkspace.description"]()}
        confirmText={t["com.myoxus.auth.sign.in"]()}
        confirmButtonOptions={{
          type: "submit",
          form: "create-workspace-sign-in-form",
          variant: "primary",
          "data-testid": "create-workspace-create-button",
        }}
      >
        <form
          id="create-workspace-sign-in-form"
          onSubmit={(event) => {
            event.preventDefault();
            openSignIn();
          }}
        >
          <UI.Stack gap="sm">
            <UI.Input
              autoFocus
              data-autofocus
              data-testid="create-workspace-input"
              label={nameLabel}
              required
              maxLength={64}
              value={name}
              error={
                nameChecked && !name.trim()
                  ? t["com.myoxus.document-metadata.validation.required"]({
                      label: nameLabel,
                    })
                  : undefined
              }
              onChange={(val) => {
                setName(val);
                if (nameChecked) setNameChecked(false);
              }}
            />
            {target(false)}
          </UI.Stack>
        </form>
      </UI.ConfirmModal>
    );
  }

  if (!activeServer || !account) return null;

  return (
    <CloudBranch
      key={JSON.stringify([activeServer.id, account.id])}
      modal={modal}
      server={activeServer}
      actorId={account.id}
      initialStarterPackageId={initialStarterPackageId}
      name={name}
      onNameChange={setName}
      target={target}
      onCreated={(metadata, defaultDocId) =>
        close(defaultDocId ? { metadata, defaultDocId } : { metadata })
      }
    />
  );
}
