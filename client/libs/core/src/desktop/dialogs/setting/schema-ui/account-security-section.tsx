// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { TotpQrCode } from "@myoxus/core/components/security/totp-qr-code";
import {
  AuthService,
  GraphQLService,
  isWebAuthnSupported,
} from "@myoxus/core/modules/server";
import { UserFriendlyError } from "@myoxus/error";
import {
  beginTotpEnrollmentMutation,
  confirmTotpEnrollmentMutation,
  deletePasskeyMutation,
  disableTotpMfaMutation,
  getAccountSecurityQuery,
  type GetAccountSecurityQuery,
  regenerateMfaRecoveryCodesMutation,
  renamePasskeyMutation,
  revokeActiveSessionMutation,
  revokeOtherSessionsMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useService } from "@myoxus/infra";
import {
  Badge,
  Button,
  Center,
  Checkbox,
  ConfirmModal,
  Divider,
  Group,
  Input,
  Modal,
  MyoxusText,
  notify,
  Paper,
  SettingsNotice,
  SettingsRow,
  SettingsSection,
  SimpleGrid,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useState } from "react";

type SecuritySnapshot = GetAccountSecurityQuery;
type PasskeyItem = NonNullable<
  SecuritySnapshot["currentUser"]
>["passkeys"][number];

function downloadRecoveryCodesFile(codes: string[]) {
  const blob = new Blob(
    [`Myoxus MFA Recovery Codes\n\n${codes.join("\n")}\n`],
    { type: "text/plain;charset=utf-8" },
  );
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = "myoxus-recovery-codes.txt";
  anchor.click();
  URL.revokeObjectURL(url);
}

function formatTimestamp(
  language: string,
  raw: string | null | undefined,
): string {
  if (!raw) return "—";
  const date = new Date(raw);
  if (Number.isNaN(date.getTime())) return raw;
  return new Intl.DateTimeFormat(language || undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(date);
}

/**
 * Mantine/Facade Account Security section covering local TOTP MFA (client-local
 * QR SVG, manual key, single-use recovery codes), Passkeys (WebAuthn), and
 * self-service Active Sessions inventory & revocation.
 */
export function AccountSecuritySection() {
  const i18n = useI18n();
  const authSvc = useService(AuthService);
  const gqlSvc = useService(GraphQLService);
  const passkeysSupported = isWebAuthnSupported();

  const [snapshot, setSnapshot] = useState<SecuritySnapshot | null>(null);
  const [loading, setLoading] = useState(true);

  // TOTP enrollment & recovery codes modal state
  const [setupOpen, setSetupOpen] = useState(false);
  const [setupPayload, setSetupPayload] = useState<{
    secret: string;
    otpauthUri: string;
    issuer: string;
  } | null>(null);
  const [setupCode, setSetupCode] = useState("");
  const [setupBusy, setSetupBusy] = useState(false);

  // One-time recovery codes modal (must confirm saved before closing)
  const [recoveryCodes, setRecoveryCodes] = useState<string[] | null>(null);
  const [recoverySaved, setRecoverySaved] = useState(false);

  // Regenerate recovery codes / Disable TOTP re-auth modal
  const [mfaActionModal, setMfaActionModal] = useState<
    "regenerate" | "disable" | null
  >(null);
  const [mfaActionCode, setMfaActionCode] = useState("");
  const [mfaActionBusy, setMfaActionBusy] = useState(false);

  // Passkeys add / rename / remove state
  const [newPasskeyLabel, setNewPasskeyLabel] = useState("");
  const [registeringPasskey, setRegisteringPasskey] = useState(false);
  const [renamingPasskey, setRenamingPasskey] = useState<PasskeyItem | null>(
    null,
  );
  const [renameDraft, setRenameDraft] = useState("");
  const [removingPasskey, setRemovingPasskey] = useState<PasskeyItem | null>(
    null,
  );
  const [passkeyBusy, setPasskeyBusy] = useState(false);

  // Active sessions busy tracking
  const [revokingSessionId, setRevokingSessionId] = useState<string | null>(
    null,
  );
  const [revokingOthers, setRevokingOthers] = useState(false);

  const reload = useCallback(async () => {
    try {
      const data = await gqlSvc.gql({ query: getAccountSecurityQuery });
      setSnapshot(data);
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setLoading(false);
    }
  }, [gqlSvc]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const user = snapshot?.currentUser ?? null;
  const sessions = snapshot?.activeSessions ?? [];
  const otherSessionCount = sessions.filter((s) => !s.isCurrent).length;

  const onStartTotpSetup = useAsyncCallback(async () => {
    setSetupBusy(true);
    try {
      const res = await gqlSvc.gql({ query: beginTotpEnrollmentMutation });
      setSetupPayload(res.beginTotpEnrollment);
      setSetupCode("");
      setSetupOpen(true);
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setSetupBusy(false);
    }
  }, [gqlSvc]);

  const onConfirmTotpSetup = useAsyncCallback(async () => {
    if (!setupCode.trim() || setupBusy) return;
    setSetupBusy(true);
    try {
      const res = await gqlSvc.gql({
        query: confirmTotpEnrollmentMutation,
        variables: { code: setupCode.trim() },
      });
      setSetupOpen(false);
      setSetupPayload(null);
      setSetupCode("");
      setRecoverySaved(false);
      setRecoveryCodes(res.confirmTotpEnrollment.recoveryCodes);
      await reload();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setSetupBusy(false);
    }
  }, [gqlSvc, reload, setupBusy, setupCode]);

  const onSubmitMfaAction = useAsyncCallback(async () => {
    if (!mfaActionModal || !mfaActionCode.trim() || mfaActionBusy) return;
    setMfaActionBusy(true);
    try {
      if (mfaActionModal === "regenerate") {
        const res = await gqlSvc.gql({
          query: regenerateMfaRecoveryCodesMutation,
          variables: { code: mfaActionCode.trim() },
        });
        setMfaActionModal(null);
        setMfaActionCode("");
        setRecoverySaved(false);
        setRecoveryCodes(res.regenerateMfaRecoveryCodes.recoveryCodes);
      } else {
        await gqlSvc.gql({
          query: disableTotpMfaMutation,
          variables: { code: mfaActionCode.trim() },
        });
        setMfaActionModal(null);
        setMfaActionCode("");
      }
      await reload();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setMfaActionBusy(false);
    }
  }, [gqlSvc, mfaActionBusy, mfaActionCode, mfaActionModal, reload]);

  const onCopySecret = useCallback(async () => {
    if (!setupPayload) return;
    await navigator.clipboard?.writeText(setupPayload.secret);
    notify.success({
      title: i18n["com.myoxus.settings.security.mfa.setup.secret-copied"](),
    });
  }, [i18n, setupPayload]);

  const onCopyRecoveryCodes = useCallback(async () => {
    if (!recoveryCodes) return;
    await navigator.clipboard?.writeText(recoveryCodes.join("\n"));
    notify.success({
      title: i18n["com.myoxus.settings.security.mfa.recovery.copied"](),
    });
  }, [i18n, recoveryCodes]);

  const onAddPasskey = useAsyncCallback(async () => {
    if (registeringPasskey) return;
    setRegisteringPasskey(true);
    try {
      await authSvc.registerPasskey(newPasskeyLabel.trim() || undefined);
      setNewPasskeyLabel("");
      await reload();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setRegisteringPasskey(false);
    }
  }, [authSvc, newPasskeyLabel, registeringPasskey, reload]);

  const onConfirmRenamePasskey = useAsyncCallback(async () => {
    if (!renamingPasskey || !renameDraft.trim() || passkeyBusy) return;
    setPasskeyBusy(true);
    try {
      await gqlSvc.gql({
        query: renamePasskeyMutation,
        variables: { id: renamingPasskey.id, label: renameDraft.trim() },
      });
      setRenamingPasskey(null);
      setRenameDraft("");
      await reload();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setPasskeyBusy(false);
    }
  }, [gqlSvc, passkeyBusy, reload, renameDraft, renamingPasskey]);

  const onConfirmRemovePasskey = useAsyncCallback(async () => {
    if (!removingPasskey || passkeyBusy) return;
    setPasskeyBusy(true);
    try {
      await gqlSvc.gql({
        query: deletePasskeyMutation,
        variables: { id: removingPasskey.id },
      });
      setRemovingPasskey(null);
      await reload();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setPasskeyBusy(false);
    }
  }, [gqlSvc, passkeyBusy, reload, removingPasskey]);

  const onRevokeSession = useAsyncCallback(
    async (sessionId: string, isCurrent: boolean) => {
      setRevokingSessionId(sessionId);
      try {
        await gqlSvc.gql({
          query: revokeActiveSessionMutation,
          variables: { sessionId },
        });
        if (isCurrent) {
          authSvc.session.revalidate();
        } else {
          await reload();
        }
      } catch (err) {
        notify.error({ title: UserFriendlyError.fromAny(err).message });
      } finally {
        setRevokingSessionId(null);
      }
    },
    [authSvc, gqlSvc, reload],
  );

  const onRevokeOtherSessions = useAsyncCallback(async () => {
    if (revokingOthers) return;
    setRevokingOthers(true);
    try {
      const res = await gqlSvc.gql({ query: revokeOtherSessionsMutation });
      notify.success({
        title: i18n[
          "com.myoxus.settings.security.sessions.revoked-others-toast"
        ]({
          count: String(res.revokeOtherSessions),
        }),
      });
      await reload();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setRevokingOthers(false);
    }
  }, [gqlSvc, i18n, reload, revokingOthers]);

  return (
    <SettingsSection
      title={i18n["com.myoxus.settings.security.title"]()}
      data-testid="account-security-section"
    >
      <Stack gap="md">
        {/* 1. Local TOTP MFA */}
        <SettingsRow
          name={i18n["com.myoxus.settings.security.mfa.title"]()}
          desc={i18n["com.myoxus.settings.security.mfa.desc"]()}
        >
          <Group gap="xs" wrap="wrap" justify="flex-end">
            <Badge
              tone={user?.mfaEnabled ? "success" : "neutral"}
              data-testid="account-mfa-status-badge"
            >
              {user?.mfaEnabled
                ? i18n["com.myoxus.settings.security.mfa.status.enabled"]()
                : i18n["com.myoxus.settings.security.mfa.status.disabled"]()}
            </Badge>
            {user?.mfaRequiredByPolicy ? (
              <Badge tone="warning">
                {i18n["com.myoxus.settings.security.mfa.status.required"]()}
              </Badge>
            ) : null}
            {user?.mfaEnabled ? (
              <>
                <MyoxusText typographySlot="caption" tone="secondary">
                  {i18n["com.myoxus.settings.security.mfa.recovery-remaining"]({
                    count: String(user.mfaRecoveryCodesRemaining),
                  })}
                </MyoxusText>
                <Button
                  variant="secondary"
                  data-testid="mfa-regenerate-button"
                  onClick={() => {
                    setMfaActionCode("");
                    setMfaActionModal("regenerate");
                  }}
                >
                  {i18n["com.myoxus.settings.security.mfa.action.regenerate"]()}
                </Button>
                <Button
                  variant="error"
                  data-testid="mfa-disable-button"
                  onClick={() => {
                    setMfaActionCode("");
                    setMfaActionModal("disable");
                  }}
                >
                  {i18n["com.myoxus.settings.security.mfa.action.disable"]()}
                </Button>
              </>
            ) : (
              <Button
                variant="primary"
                loading={setupBusy}
                disabled={loading}
                data-testid="mfa-setup-button"
                onClick={onStartTotpSetup}
              >
                {i18n["com.myoxus.settings.security.mfa.action.setup"]()}
              </Button>
            )}
          </Group>
        </SettingsRow>

        <Divider />

        {/* 2. Passkeys (WebAuthn) */}
        <Stack gap="xs" data-testid="account-passkeys-section">
          <SettingsRow
            name={i18n["com.myoxus.settings.security.passkeys.title"]()}
            desc={i18n["com.myoxus.settings.security.passkeys.desc"]()}
          />
          <Group gap="xs" wrap="nowrap">
            <Input
              value={newPasskeyLabel}
              placeholder={i18n[
                "com.myoxus.settings.security.passkeys.label-placeholder"
              ]()}
              maxLength={100}
              disabled={!passkeysSupported || registeringPasskey}
              data-testid="passkey-label-input"
              onChange={setNewPasskeyLabel}
            />
            <Button
              variant="secondary"
              loading={registeringPasskey}
              disabled={!passkeysSupported || loading}
              data-testid="add-passkey-button"
              onClick={onAddPasskey}
            >
              {i18n["com.myoxus.settings.security.passkeys.add"]()}
            </Button>
          </Group>

          {!passkeysSupported ? (
            <SettingsNotice tone="info">
              {i18n["com.myoxus.settings.security.passkeys.unsupported"]()}
            </SettingsNotice>
          ) : null}

          {user && user.passkeys.length > 0 ? (
            <Stack gap="xs">
              {user.passkeys.map((pk) => (
                <Paper
                  key={pk.id}
                  withBorder
                  p="sm"
                  radius="md"
                  data-testid={`passkey-row-${pk.id}`}
                >
                  <Group justify="space-between" align="center" wrap="nowrap">
                    <Stack gap={2}>
                      <MyoxusText typographySlot="card-title">
                        {pk.label}
                      </MyoxusText>
                      <MyoxusText typographySlot="caption" tone="secondary">
                        {pk.lastUsedAt
                          ? i18n[
                              "com.myoxus.settings.security.passkeys.last-used"
                            ]({
                              date: formatTimestamp(
                                i18n.language,
                                pk.lastUsedAt,
                              ),
                            })
                          : i18n[
                              "com.myoxus.settings.security.passkeys.never-used"
                            ]()}
                      </MyoxusText>
                    </Stack>
                    <Group gap="xs" wrap="nowrap">
                      <Button
                        variant="secondary"
                        data-testid={`rename-passkey-${pk.id}`}
                        onClick={() => {
                          setRenamingPasskey(pk);
                          setRenameDraft(pk.label);
                        }}
                      >
                        {i18n["com.myoxus.settings.security.passkeys.rename"]()}
                      </Button>
                      <Button
                        variant="error"
                        data-testid={`remove-passkey-${pk.id}`}
                        onClick={() => setRemovingPasskey(pk)}
                      >
                        {i18n["com.myoxus.settings.security.passkeys.remove"]()}
                      </Button>
                    </Group>
                  </Group>
                </Paper>
              ))}
            </Stack>
          ) : (
            <MyoxusText typographySlot="body-small" tone="secondary">
              {i18n["com.myoxus.settings.security.passkeys.empty"]()}
            </MyoxusText>
          )}
        </Stack>

        <Divider />

        {/* 3. Active Sessions */}
        <Stack gap="xs" data-testid="account-active-sessions-section">
          <SettingsRow
            name={i18n["com.myoxus.settings.security.sessions.title"]()}
            desc={i18n["com.myoxus.settings.security.sessions.desc"]()}
          >
            <Button
              variant="secondary"
              loading={revokingOthers}
              disabled={loading || otherSessionCount === 0}
              data-testid="revoke-other-sessions-button"
              onClick={onRevokeOtherSessions}
            >
              {i18n["com.myoxus.settings.security.sessions.revoke-others"]()}
            </Button>
          </SettingsRow>

          <TableScrollContainer minWidth="23.75rem">
            <Table data-testid="active-sessions-table">
              <TableHeader>
                <TableRow>
                  <TableHead>
                    {i18n["com.myoxus.settings.security.sessions.col.device"]()}
                  </TableHead>
                  <TableHead>
                    {i18n[
                      "com.myoxus.settings.security.sessions.col.created"
                    ]()}
                  </TableHead>
                  <TableHead>
                    {i18n[
                      "com.myoxus.settings.security.sessions.col.actions"
                    ]()}
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {sessions.map((session) => (
                  <TableRow
                    key={session.id}
                    data-testid={`active-session-row-${session.id}`}
                  >
                    <TableCell>
                      <Stack gap={2}>
                        <Group gap="xs" wrap="wrap">
                          <MyoxusText typographySlot="body-small">
                            {session.userAgent ||
                              i18n[
                                "com.myoxus.settings.security.sessions.unknown-device"
                              ]()}
                          </MyoxusText>
                          {session.isCurrent ? (
                            <Badge tone="success">
                              {i18n[
                                "com.myoxus.settings.security.sessions.current"
                              ]()}
                            </Badge>
                          ) : null}
                        </Group>
                        <MyoxusText typographySlot="caption" tone="secondary">
                          {`${i18n["com.myoxus.settings.security.sessions.col.ip"]()}: ${session.ipAddress || "—"}`}
                        </MyoxusText>
                      </Stack>
                    </TableCell>
                    <TableCell>
                      <Stack gap={2}>
                        <MyoxusText typographySlot="caption" tone="secondary">
                          {formatTimestamp(i18n.language, session.createdAt)}
                        </MyoxusText>
                        <MyoxusText typographySlot="caption" tone="secondary">
                          {`${i18n["com.myoxus.settings.security.sessions.col.expires"]()}: ${formatTimestamp(i18n.language, session.expiresAt)}`}
                        </MyoxusText>
                      </Stack>
                    </TableCell>
                    <TableCell>
                      <Button
                        variant={session.isCurrent ? "error" : "secondary"}
                        loading={revokingSessionId === session.id}
                        data-testid={`revoke-session-${session.id}`}
                        onClick={() =>
                          onRevokeSession(session.id, session.isCurrent)
                        }
                      >
                        {i18n["com.myoxus.settings.security.sessions.revoke"]()}
                      </Button>
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </TableScrollContainer>
        </Stack>
      </Stack>

      {/* Modal: TOTP Enrollment with Client-Local QR SVG */}
      <Modal
        open={setupOpen}
        onOpenChange={setSetupOpen}
        title={i18n["com.myoxus.settings.security.mfa.setup.title"]()}
        width="28.75rem"
      >
        {setupPayload ? (
          <Stack gap="md">
            <MyoxusText typographySlot="body-small" tone="secondary">
              {i18n["com.myoxus.settings.security.mfa.setup.scan-hint"]()}
            </MyoxusText>
            <Center>
              <TotpQrCode
                uri={setupPayload.otpauthUri}
                ariaLabel={i18n[
                  "com.myoxus.settings.security.mfa.setup.title"
                ]()}
              />
            </Center>
            <Stack gap="0.25rem">
              <MyoxusText typographySlot="caption" tone="secondary">
                {i18n["com.myoxus.settings.security.mfa.setup.manual-secret"]()}
              </MyoxusText>
              <Group justify="space-between" align="center" gap="xs">
                <MyoxusText
                  typographySlot="mono"
                  data-testid="totp-setup-secret"
                >
                  {setupPayload.secret}
                </MyoxusText>
                <Button variant="secondary" onClick={onCopySecret}>
                  {i18n["com.myoxus.settings.security.mfa.setup.copy-secret"]()}
                </Button>
              </Group>
            </Stack>
            <Input
              value={setupCode}
              placeholder="000000"
              maxLength={12}
              data-testid="totp-setup-code-input"
              onChange={setSetupCode}
              onEnter={onConfirmTotpSetup}
            />
            <Group justify="flex-end" gap="xs">
              <Button variant="secondary" onClick={() => setSetupOpen(false)}>
                {i18n["com.myoxus.confirmModal.button.cancel"]()}
              </Button>
              <Button
                variant="primary"
                loading={setupBusy}
                disabled={!setupCode.trim() || setupBusy}
                data-testid="totp-setup-confirm-button"
                onClick={onConfirmTotpSetup}
              >
                {i18n["com.myoxus.settings.security.mfa.setup.confirm"]()}
              </Button>
            </Group>
          </Stack>
        ) : null}
      </Modal>

      {/* Modal: One-time Recovery Codes (explicit confirmation before closing) */}
      <Modal
        open={Boolean(recoveryCodes)}
        onOpenChange={(next) => {
          if (!next && recoverySaved) {
            setRecoveryCodes(null);
          }
        }}
        title={i18n["com.myoxus.settings.security.mfa.recovery.title"]()}
        width="28.75rem"
      >
        {recoveryCodes ? (
          <Stack gap="md" data-testid="mfa-recovery-codes-modal">
            <SettingsNotice tone="warning">
              {i18n["com.myoxus.settings.security.mfa.recovery.notice"]()}
            </SettingsNotice>
            <Paper withBorder p="sm" radius="md">
              <SimpleGrid cols={2} spacing="xs">
                {recoveryCodes.map((code) => (
                  <MyoxusText key={code} typographySlot="mono">
                    {code}
                  </MyoxusText>
                ))}
              </SimpleGrid>
            </Paper>
            <Group gap="xs">
              <Button variant="secondary" onClick={onCopyRecoveryCodes}>
                {i18n["com.myoxus.settings.security.mfa.recovery.copy"]()}
              </Button>
              <Button
                variant="secondary"
                onClick={() => downloadRecoveryCodesFile(recoveryCodes)}
              >
                {i18n["com.myoxus.settings.security.mfa.recovery.download"]()}
              </Button>
            </Group>
            <Checkbox
              checked={recoverySaved}
              data-testid="mfa-recovery-confirm-checkbox"
              label={i18n[
                "com.myoxus.settings.security.mfa.recovery.confirm-checkbox"
              ]()}
              onChange={(_, checked) => setRecoverySaved(checked)}
            />
            <Group justify="flex-end">
              <Button
                variant="primary"
                disabled={!recoverySaved}
                data-testid="mfa-recovery-done-button"
                onClick={() => setRecoveryCodes(null)}
              >
                {i18n["com.myoxus.settings.security.mfa.recovery.done"]()}
              </Button>
            </Group>
          </Stack>
        ) : null}
      </Modal>

      {/* Modal: Re-auth for Regenerate Recovery Codes or Disable TOTP */}
      <ConfirmModal
        open={Boolean(mfaActionModal)}
        title={
          mfaActionModal === "disable"
            ? i18n["com.myoxus.settings.security.mfa.disable.title"]()
            : i18n["com.myoxus.settings.security.mfa.regenerate.title"]()
        }
        confirmText={
          mfaActionModal === "disable"
            ? i18n["com.myoxus.settings.security.mfa.action.disable"]()
            : i18n["com.myoxus.settings.security.mfa.action.regenerate"]()
        }
        cancelText={i18n["com.myoxus.confirmModal.button.cancel"]()}
        confirmButtonOptions={{
          variant: mfaActionModal === "disable" ? "error" : "primary",
          loading: mfaActionBusy,
          disabled: !mfaActionCode.trim() || mfaActionBusy,
          "data-testid": "mfa-action-confirm-button",
        }}
        onConfirm={onSubmitMfaAction}
        onCancel={() => setMfaActionModal(null)}
      >
        <Stack gap="sm">
          <MyoxusText typographySlot="body-small" tone="secondary">
            {mfaActionModal === "disable"
              ? i18n["com.myoxus.settings.security.mfa.disable.desc"]()
              : i18n["com.myoxus.settings.security.mfa.regenerate.desc"]()}
          </MyoxusText>
          <Input
            value={mfaActionCode}
            placeholder={i18n["com.myoxus.auth.mfa.code.placeholder"]()}
            data-testid="mfa-action-code-input"
            onChange={setMfaActionCode}
            onEnter={onSubmitMfaAction}
          />
        </Stack>
      </ConfirmModal>

      {/* Modal: Rename Passkey */}
      <ConfirmModal
        open={Boolean(renamingPasskey)}
        title={i18n["com.myoxus.settings.security.passkeys.rename"]()}
        confirmText={i18n["com.myoxus.editCollection.save"]()}
        cancelText={i18n["com.myoxus.confirmModal.button.cancel"]()}
        confirmButtonOptions={{
          variant: "primary",
          loading: passkeyBusy,
          disabled: !renameDraft.trim() || passkeyBusy,
          "data-testid": "rename-passkey-confirm-button",
        }}
        onConfirm={onConfirmRenamePasskey}
        onCancel={() => setRenamingPasskey(null)}
      >
        <Input
          value={renameDraft}
          maxLength={100}
          data-testid="rename-passkey-input"
          onChange={setRenameDraft}
          onEnter={onConfirmRenamePasskey}
        />
      </ConfirmModal>

      {/* Modal: Remove Passkey */}
      <ConfirmModal
        open={Boolean(removingPasskey)}
        title={i18n["com.myoxus.settings.security.passkeys.remove"]()}
        confirmText={i18n["com.myoxus.settings.security.passkeys.remove"]()}
        cancelText={i18n["com.myoxus.confirmModal.button.cancel"]()}
        confirmButtonOptions={{
          variant: "error",
          loading: passkeyBusy,
          disabled: passkeyBusy,
          "data-testid": "remove-passkey-confirm-button",
        }}
        onConfirm={onConfirmRemovePasskey}
        onCancel={() => setRemovingPasskey(null)}
      >
        <MyoxusText typographySlot="body-small" tone="secondary">
          {removingPasskey
            ? i18n["com.myoxus.settings.security.passkeys.remove-confirm"]({
                label: removingPasskey.label,
              })
            : ""}
        </MyoxusText>
      </ConfirmModal>
    </SettingsSection>
  );
}
