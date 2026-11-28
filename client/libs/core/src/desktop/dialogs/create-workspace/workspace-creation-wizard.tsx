// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type AssistantAnswers,
  assistantAnswerPayload,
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
import {
  AssistanceMode,
  type CreateWorkspaceInput,
  prepareWorkspaceAssistantQuery,
  workspaceAssistantPackagesQuery,
  workspaceCreationQuery,
  type WorkspaceCreationResultFragmentFragment,
  WorkspaceInitialContent,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Button,
  ConfirmModal,
  FormSelect,
  Input,
  Notice,
  Stack,
  useForm,
} from "@myoxus/ui-facade";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import useSWR from "swr";

import { WorkspaceCloudForm } from "./cloud-form";
import {
  isUnacceptedWorkspaceName,
  isWorkspaceCreationGone,
  readWorkspaceCreationAttempt,
  saveWorkspaceCreationAttempt,
  type WorkspaceCreationAttempt,
  workspaceCreationAttemptKey,
  workspaceCreationReady,
} from "./model";

export type WorkspaceTargetOption = { value: Server["id"]; label: string };

/** Builds selectable workspace target options gated by local runtime capability. */
export function buildWorkspaceTargetOptions({
  servers,
  includeLocal,
  localLabel,
}: {
  servers: Server[];
  includeLocal: boolean;
  localLabel: string;
}): WorkspaceTargetOption[] {
  const remote = servers.map((s) => ({
    value: s.id,
    label: s.config$?.value?.serverName ?? s.id,
  }));
  return includeLocal
    ? [{ value: "local", label: localLabel }, ...remote]
    : remote;
}

function LocalBranch({
  target,
  onCancel,
  onCreated,
}: {
  target: ReactNode;
  onCancel: () => void;
  onCreated: (metadata: WorkspaceMetadata) => void;
}) {
  const t = useI18n();
  const workspaces = useService(WorkspacesService);
  const form = useForm({ initialValues: { name: "" } });
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);

  const submit = async () => {
    const trimmed = form.values.name.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    setFailed(false);
    try {
      onCreated(
        await workspaces.create("local", undefined, {
          kind: "local-empty",
          name: trimmed,
          assistanceMode: AssistanceMode.Guided,
        }),
      );
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
    }
  };

  return (
    <ConfirmModal
      open
      title={t["com.myoxus.nameWorkspace.title"]()}
      description={t["com.myoxus.nameWorkspace.description"]()}
      confirmText={t["com.myoxus.nameWorkspace.button.create"]()}
      cancelText={t["Cancel"]()}
      confirmButtonOptions={{
        variant: "primary",
        loading: busy,
        disabled: !form.values.name.trim() || busy,
        "data-testid": "create-workspace-create-button",
      }}
      closeButtonOptions={{ "data-testid": "create-workspace-close-button" }}
      onConfirm={() => void submit()}
      onCancel={onCancel}
    >
      <Stack gap="sm">
        <Input
          autoFocus
          data-autofocus
          data-testid="create-workspace-input"
          label={t["com.myoxus.nameWorkspace.subtitle.workspace-name"]()}
          value={form.values.name}
          disabled={busy}
          maxLength={64}
          onChange={(v) => form.setFieldValue("name", v)}
        />
        {target}
        {failed ? (
          <Notice tone="error">
            {t["com.myoxus.create-workspace.error.message"]()}
          </Notice>
        ) : null}
      </Stack>
    </ConfirmModal>
  );
}

function CloudBranch({
  server,
  actorId,
  target,
  onCancel,
  onCreated,
}: {
  server: Server;
  actorId: string;
  target: ReactNode;
  onCancel: () => void;
  onCreated: (metadata: WorkspaceMetadata) => void;
}) {
  const t = useI18n();
  const state = useService(GlobalState);
  const workspaces = useService(WorkspacesService);
  const storageKey = workspaceCreationAttemptKey(server.id, actorId);

  const [name, setName] = useState("");
  const [mode, setMode] = useState<AssistanceMode>(AssistanceMode.Manual);
  const [retained, setRetained] = useState<
    WorkspaceCreationAttempt | undefined
  >();
  const [receipt, setReceipt] =
    useState<WorkspaceCreationResultFragmentFragment | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const [nameError, setNameError] = useState<string | undefined>();

  const mountedRef = useRef(true);
  const ownerValidRef = useRef(true);
  const submittingRef = useRef(false);

  const isOwner = useCallback(
    () =>
      mountedRef.current &&
      ownerValidRef.current &&
      server.scope.get(AuthService).session.account$.value?.id === actorId,
    [actorId, server],
  );

  const lookupReceipt = useCallback(
    async (requestId: string) => {
      const res = await server.gql({
        query: workspaceCreationQuery,
        variables: { requestId },
      });
      if (res.currentUser?.id !== actorId) {
        throw new Error("Foreign receipt owner");
      }
      return res.currentUser.workspaceCreation ?? null;
    },
    [actorId, server],
  );

  useEffect(() => {
    mountedRef.current = true;
    let alive = true;
    const sub = server.scope
      .get(AuthService)
      .session.account$.subscribe((acc) => {
        if (acc?.id !== actorId) ownerValidRef.current = false;
      });
    void server.scope
      .get(UserPreferencesService)
      .getAssistance()
      .then((res) => alive && res?.mode && setMode(res.mode))
      .catch(() => {});
    void (async () => {
      try {
        const stored = await readWorkspaceCreationAttempt(state, storageKey);
        if (!alive || !isOwner()) return;
        setRetained(stored);
        if (stored?.input.requestId) {
          setName(stored.input.name);
          const remote = await lookupReceipt(stored.input.requestId);
          if (alive && isOwner()) {
            setReceipt(remote);
            if (!remote) setFailed(true);
          }
        }
      } catch {
        if (alive && isOwner()) setFailed(true);
      }
    })();
    return () => {
      alive = false;
      mountedRef.current = false;
      sub.unsubscribe();
    };
  }, [actorId, isOwner, lookupReceipt, server, state, storageKey]);

  const descriptor = useSWR(
    ["workspace-assistant-packages", server.id, actorId],
    async () => {
      const res = await server.gql({ query: workspaceAssistantPackagesQuery });
      return res.currentUser?.id === actorId
        ? (res.currentUser.assistantPackages ?? [])
        : [];
    },
  ).data?.[0];

  const finishWithMetadata = async (metadata: WorkspaceMetadata) => {
    await writeGlobalStateConfirmed(state, storageKey, undefined);
    setRetained(undefined);
    onCreated(metadata);
  };

  const openConfirmed = async (
    confirmed: WorkspaceCreationResultFragmentFragment,
  ) => {
    await workspaces.list.waitForRevalidation();
    if (!isOwner()) return;
    const found = workspaces.list.workspaces$.value.find(
      (w) => w.id === confirmed.workspaceId,
    );
    await finishWithMetadata(
      found ??
        ({
          id: confirmed.workspaceId,
          flavour: server.id,
          name: retained?.input.name || name,
          initialized: true,
        } as WorkspaceMetadata),
    );
  };

  const runCreate = async (input: CreateWorkspaceInput) => {
    const metadata = await workspaces.create(server.id, async () => {}, {
      kind: "cloud-empty",
      input,
    });
    if (isOwner()) await finishWithMetadata(metadata);
  };

  const handleSubmit = async (answers: AssistantAnswers) => {
    if (submittingRef.current || !descriptor || !isOwner()) return;
    submittingRef.current = true;
    setBusy(true);
    setFailed(false);
    setNameError(undefined);
    try {
      if (retained) {
        const existing = await lookupReceipt(retained.input.requestId);
        if (!isOwner()) return;
        if (existing && workspaceCreationReady(existing))
          await openConfirmed(existing);
        else await runCreate(retained.input);
        return;
      }
      const prepared = (
        await server.gql({
          query: prepareWorkspaceAssistantQuery,
          variables: {
            input: {
              identity: descriptor.identity,
              answers: assistantAnswerPayload(
                visibleAssistantAnswers(descriptor, answers, true),
              ),
            },
          },
        })
      ).currentUser?.prepareWorkspaceAssistant;
      if (!prepared || !isOwner()) throw new Error("Prepare failed");
      const input: CreateWorkspaceInput = {
        name: prepared.name,
        initialContent: WorkspaceInitialContent.Empty,
        assistanceMode: prepared.assistanceMode,
        requestId: createOperationUuid(),
        assistantConfirmation: {
          identity: prepared.package,
          answers: Object.fromEntries(
            prepared.answers.map((a) => [a.input, a.value]),
          ),
          planDigest: prepared.planDigest,
        },
      };
      await saveWorkspaceCreationAttempt(state, storageKey, { input });
      if (!isOwner()) return;
      setRetained({ input });
      await runCreate(input);
    } catch (err) {
      if (!isOwner()) return;
      if (isUnacceptedWorkspaceName(err)) {
        setNameError(t["com.myoxus.create-workspace.error.message"]());
        await writeGlobalStateConfirmed(state, storageKey, undefined).catch(
          () => {},
        );
        setRetained(undefined);
      } else if (isWorkspaceCreationGone(err) && retained) {
        const goneAttempt = { ...retained, gone: true };
        await saveWorkspaceCreationAttempt(
          state,
          storageKey,
          goneAttempt,
        ).catch(() => {});
        setRetained(goneAttempt);
        setFailed(true);
      } else setFailed(true);
    } finally {
      submittingRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const baseModal = {
    open: true,
    title: t["com.myoxus.nameWorkspace.title"](),
    cancelText: t["Cancel"](),
    closeButtonOptions: { "data-testid": "create-workspace-close-button" },
    onCancel,
  };

  if (receipt && workspaceCreationReady(receipt)) {
    return (
      <ConfirmModal
        {...baseModal}
        confirmText={t["com.myoxus.workspace-import.open"]()}
        confirmButtonOptions={{
          variant: "primary",
          loading: busy,
          "data-testid": "create-workspace-open-button",
        }}
        onConfirm={() => {
          setBusy(true);
          void openConfirmed(receipt).finally(
            () => mountedRef.current && setBusy(false),
          );
        }}
      >
        <Notice tone="success">
          {t["com.myoxus.create-workspace.recovery"]()}
        </Notice>
      </ConfirmModal>
    );
  }
  if (!descriptor) {
    return (
      <ConfirmModal
        {...baseModal}
        confirmText={t["com.myoxus.nameWorkspace.button.create"]()}
        confirmButtonOptions={{
          disabled: true,
          "data-testid": "create-workspace-create-button",
        }}
      >
        {target}
      </ConfirmModal>
    );
  }

  const isGone = Boolean(retained?.gone);
  return (
    <WorkspaceCloudForm
      descriptor={descriptor}
      mode={mode}
      name={name}
      onNameChange={(val) => {
        setName(val);
        setNameError(undefined);
      }}
      disabled={busy || Boolean(retained)}
      target={target}
      nameError={nameError}
      onSubmit={(answers) => void handleSubmit(answers)}
    >
      {(answers, _validate, formNode) => (
        <ConfirmModal
          {...baseModal}
          description={t["com.myoxus.nameWorkspace.description"]()}
          confirmText={
            isGone
              ? t["com.myoxus.create-workspace.discard-gone"]()
              : t["com.myoxus.nameWorkspace.button.create"]()
          }
          confirmButtonOptions={{
            type: isGone || retained ? "button" : "submit",
            form: isGone || retained ? undefined : "create-workspace-form",
            variant: "primary",
            loading: busy,
            disabled: busy || (!retained && !name.trim()),
            "data-testid": "create-workspace-create-button",
          }}
          onConfirm={() => {
            if (isGone) {
              void writeGlobalStateConfirmed(state, storageKey, undefined).then(
                () => {
                  if (isOwner()) {
                    setRetained(undefined);
                    setFailed(false);
                  }
                },
              );
            } else if (retained) void handleSubmit(answers);
          }}
        >
          <Stack gap="sm">
            {formNode}
            {failed ? (
              <Notice tone="error">
                {isGone
                  ? t["com.myoxus.create-workspace.source-unavailable"]()
                  : t["com.myoxus.create-workspace.error.message"]()}
              </Notice>
            ) : null}
          </Stack>
        </ConfirmModal>
      )}
    </WorkspaceCloudForm>
  );
}

/** Workspace creation dialog uniting target selection, auth gating, durable cloud creation, and local fallback. */
export function CreateWorkspaceDialog({
  close,
  serverId: initialServerId,
}: DialogComponentProps<GLOBAL_DIALOG_SCHEMA["create-workspace"]>) {
  const t = useI18n();
  const serversService = useService(ServersService);
  const globalDialogs = useService(GlobalDialogService);
  const servers = useLiveData(serversService.servers$);
  const selectedDefault = useLiveData(serversService.selectedServerId$);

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

  const options = useMemo(
    () =>
      buildWorkspaceTargetOptions({
        servers,
        includeLocal: canUseLocalWorkspaces(),
        localLabel: t["com.myoxus.workspaceList.workspaceListType.local"](),
      }),
    [servers, t],
  );
  const target =
    options.length > 1 ? (
      <FormSelect
        data={options}
        data-testid="server-selector-trigger"
        label={t["com.myoxus.nameWorkspace.subtitle.workspace-type"]()}
        value={activeId}
        onChange={(next) => next && setServerId(next)}
      />
    ) : null;

  if (activeId === "local" && canUseLocalWorkspaces()) {
    return (
      <LocalBranch
        target={target}
        onCancel={() => close()}
        onCreated={(metadata) => close({ metadata })}
      />
    );
  }
  if (activeServer && !account) {
    const openSignIn = () =>
      globalDialogs.open("sign-in", { server: activeServer.id });
    return (
      <ConfirmModal
        open
        title={t["com.myoxus.nameWorkspace.title"]()}
        confirmText={t["com.myoxus.auth.sign.in"]()}
        cancelText={t["Cancel"]()}
        confirmButtonOptions={{
          variant: "primary",
          "data-testid": "create-workspace-create-button",
        }}
        closeButtonOptions={{ "data-testid": "create-workspace-close-button" }}
        onConfirm={openSignIn}
        onCancel={() => close()}
      >
        <Stack gap="sm">
          {target}
          <Button variant="secondary" onClick={openSignIn}>
            {t["com.myoxus.auth.sign.in"]()}
          </Button>
        </Stack>
      </ConfirmModal>
    );
  }
  if (!activeServer || !account) return null;

  return (
    <CloudBranch
      server={activeServer}
      actorId={account.id}
      target={target}
      onCancel={() => close()}
      onCreated={(metadata) => close({ metadata })}
    />
  );
}
