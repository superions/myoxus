// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { TotpQrCode } from "@myoxus/core/components/security/totp-qr-code";
import {
  AuthService,
  isWebAuthnSupported,
  ServerService,
} from "@myoxus/core/modules/server";
import type { AuthSessionStatus } from "@myoxus/core/modules/server/entities/session";
import { UserFriendlyError } from "@myoxus/error";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import {
  AuthActionStack,
  AuthContainer,
  AuthContent,
  AuthFooter,
  AuthHeader,
  AuthInput,
  AuthNotice,
  Button,
  Center,
  Checkbox,
  Group,
  MyoxusText,
  notify,
  Paper,
  SimpleGrid,
  Stack,
} from "@myoxus/ui-facade";
import {
  type Dispatch,
  type SetStateAction,
  useCallback,
  useEffect,
  useState,
} from "react";

import type { SignInState } from ".";
import { AuthContextNotice } from "./auth-context";
import { Back } from "./back";

function downloadRecoveryCodes(codes: string[]) {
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

export const MfaChallengeStep = ({
  state,
  changeState,
  onAuthenticated,
}: {
  state: SignInState;
  changeState: Dispatch<SetStateAction<SignInState>>;
  onAuthenticated?: (status: AuthSessionStatus) => void;
}) => {
  const t = useI18n();
  const authService = useService(AuthService);
  const serverService = useService(ServerService);
  const serverName = useLiveData(
    serverService.server.config$.selector((c) => c.serverName),
  );
  const loginStatus = useLiveData(authService.session.status$);
  const challenge = state.mfaChallenge;

  const [code, setCode] = useState("");
  const [codeError, setCodeError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  // Forced first-time TOTP enrollment state when `enrollmentRequired` is true.
  const [enrollSetup, setEnrollSetup] = useState<{
    secret: string;
    otpauthUri: string;
    issuer: string;
  } | null>(null);
  const [recoveryCodes, setRecoveryCodes] = useState<string[] | null>(null);
  const [savedConfirmed, setSavedConfirmed] = useState(false);

  useEffect(() => {
    if (loginStatus === "authenticated" && !recoveryCodes) {
      notify.success({
        title: t["com.myoxus.auth.toast.title.signed-in"](),
        message: t["com.myoxus.auth.toast.message.signed-in"](),
      });
      onAuthenticated?.(loginStatus);
    }
  }, [loginStatus, onAuthenticated, recoveryCodes, t]);

  useEffect(() => {
    if (!challenge?.enrollmentRequired || enrollSetup || recoveryCodes) return;
    let active = true;
    authService
      .beginMfaEnrollChallenge(challenge.challengeToken)
      .then((setup) => {
        if (active) setEnrollSetup(setup);
      })
      .catch((err) => {
        if (active) {
          setCodeError(UserFriendlyError.fromAny(err).message);
        }
      });
    return () => {
      active = false;
    };
  }, [authService, challenge, enrollSetup, recoveryCodes]);

  const onVerify = useAsyncCallback(async () => {
    if (!challenge || !code.trim() || submitting) return;
    setSubmitting(true);
    setCodeError(null);
    try {
      if (challenge.enrollmentRequired) {
        const res = await authService.confirmMfaEnrollChallenge(
          challenge.challengeToken,
          code.trim(),
        );
        setRecoveryCodes(res.recoveryCodes);
      } else {
        await authService.verifyMfaChallenge(
          challenge.challengeToken,
          code.trim(),
        );
      }
    } catch (err) {
      const error = UserFriendlyError.fromAny(err);
      setCodeError(error.message);
    } finally {
      setSubmitting(false);
    }
  }, [authService, challenge, code, submitting]);

  const onUsePasskey = useAsyncCallback(async () => {
    if (!challenge || submitting) return;
    setSubmitting(true);
    setCodeError(null);
    try {
      await authService.signInWithPasskey({
        mfaChallengeToken: challenge.challengeToken,
      });
    } catch (err) {
      const error = UserFriendlyError.fromAny(err);
      setCodeError(error.message);
    } finally {
      setSubmitting(false);
    }
  }, [authService, challenge, submitting]);

  const onCopySecret = useCallback(async () => {
    if (!enrollSetup) return;
    await navigator.clipboard?.writeText(enrollSetup.secret);
    notify.success({
      title: t["com.myoxus.settings.security.mfa.setup.secret-copied"](),
    });
  }, [enrollSetup, t]);

  const onCopyRecovery = useCallback(async () => {
    if (!recoveryCodes) return;
    await navigator.clipboard?.writeText(recoveryCodes.join("\n"));
    notify.success({
      title: t["com.myoxus.settings.security.mfa.recovery.copied"](),
    });
  }, [recoveryCodes, t]);

  const onFinishEnrollment = useCallback(() => {
    setRecoveryCodes(null);
    authService.session.revalidate();
    onAuthenticated?.("authenticated");
  }, [authService, onAuthenticated]);

  if (!challenge) {
    return null;
  }

  const canUsePasskey =
    !challenge.enrollmentRequired &&
    challenge.methods.includes("webauthn") &&
    isWebAuthnSupported();

  return (
    <AuthContainer>
      <AuthHeader
        title={
          challenge.enrollmentRequired
            ? t["com.myoxus.auth.mfa.enroll.title"]()
            : t["com.myoxus.auth.mfa.title"]()
        }
        subTitle={serverName}
      />
      <AuthContextNotice authContext={state.authContext} />

      <AuthContent>
        {recoveryCodes ? (
          <Stack gap="sm" data-testid="mfa-enroll-recovery-codes">
            <AuthNotice tone="info">
              {t["com.myoxus.settings.security.mfa.recovery.notice"]()}
            </AuthNotice>
            <Paper withBorder p="sm" radius="md">
              <SimpleGrid cols={2} spacing="xs">
                {recoveryCodes.map((item) => (
                  <MyoxusText key={item} typographySlot="mono">
                    {item}
                  </MyoxusText>
                ))}
              </SimpleGrid>
            </Paper>
            <Group gap="xs">
              <Button variant="secondary" onClick={onCopyRecovery}>
                {t["com.myoxus.settings.security.mfa.recovery.copy"]()}
              </Button>
              <Button
                variant="secondary"
                onClick={() => downloadRecoveryCodes(recoveryCodes)}
              >
                {t["com.myoxus.settings.security.mfa.recovery.download"]()}
              </Button>
            </Group>
            <Checkbox
              checked={savedConfirmed}
              data-testid="mfa-enroll-recovery-confirm"
              label={t[
                "com.myoxus.settings.security.mfa.recovery.confirm-checkbox"
              ]()}
              onChange={(_, checked) => setSavedConfirmed(checked)}
            />
            <Button
              variant="primary"
              size="extraLarge"
              block
              disabled={!savedConfirmed}
              data-testid="mfa-enroll-continue-button"
              onClick={onFinishEnrollment}
            >
              {t["com.myoxus.auth.mfa.enroll.continue"]()}
            </Button>
          </Stack>
        ) : (
          <Stack gap="sm">
            <MyoxusText tone="secondary" typographySlot="body-small">
              {challenge.enrollmentRequired
                ? t["com.myoxus.auth.mfa.enroll.subtitle"]()
                : t["com.myoxus.auth.mfa.subtitle"]()}
            </MyoxusText>

            {challenge.enrollmentRequired && enrollSetup ? (
              <Stack gap="xs">
                <Center>
                  <TotpQrCode
                    uri={enrollSetup.otpauthUri}
                    ariaLabel={t[
                      "com.myoxus.settings.security.mfa.setup.title"
                    ]()}
                  />
                </Center>
                <Group justify="space-between" align="center" gap="xs">
                  <MyoxusText
                    typographySlot="mono"
                    data-testid="mfa-enroll-secret"
                  >
                    {enrollSetup.secret}
                  </MyoxusText>
                  <Button variant="secondary" onClick={onCopySecret}>
                    {t["com.myoxus.settings.security.mfa.setup.copy-secret"]()}
                  </Button>
                </Group>
              </Stack>
            ) : null}

            <AuthInput
              autoFocus
              data-testid="mfa-code-input"
              label={
                challenge.enrollmentRequired
                  ? t["com.myoxus.settings.security.mfa.setup.code-label"]()
                  : t["com.myoxus.auth.mfa.code.label"]()
              }
              name="totp-code"
              autoComplete="one-time-code"
              placeholder={t["com.myoxus.auth.mfa.code.placeholder"]()}
              value={code}
              onChange={(val) => {
                setCode(val);
                if (codeError) setCodeError(null);
              }}
              error={Boolean(codeError)}
              errorHint={codeError ?? ""}
              onEnter={onVerify}
            />

            <AuthActionStack>
              <Button
                data-testid="mfa-verify-button"
                variant="primary"
                size="extraLarge"
                block
                loading={submitting}
                disabled={submitting || !code.trim()}
                onClick={onVerify}
              >
                {challenge.enrollmentRequired
                  ? t["com.myoxus.settings.security.mfa.setup.confirm"]()
                  : t["com.myoxus.auth.mfa.verify"]()}
              </Button>
              {canUsePasskey ? (
                <Button
                  data-testid="mfa-passkey-button"
                  variant="secondary"
                  size="large"
                  block
                  disabled={submitting}
                  onClick={onUsePasskey}
                >
                  {t["com.myoxus.auth.mfa.use-passkey"]()}
                </Button>
              ) : null}
            </AuthActionStack>
          </Stack>
        )}
      </AuthContent>
      {!recoveryCodes ? (
        <AuthFooter>
          <Back changeState={changeState} />
        </AuthFooter>
      ) : null}
    </AuthContainer>
  );
};
