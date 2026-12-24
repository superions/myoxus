import { UserFriendlyError } from "@myoxus/error";
import type { OAuthProviderType } from "@myoxus/graphql";
import { OnEvent, Service } from "@myoxus/infra";
import { track } from "@myoxus/track";
import { nanoid } from "nanoid";
import { distinctUntilChanged, map, skip } from "rxjs";

import type { GlobalDialogService } from "../../dialogs";
import { ApplicationFocused } from "../../lifecycle";
import type { UrlService } from "../../url";
import { AuthSession } from "../entities/session";
import { AccountChanged } from "../events/account-changed";
import { AccountLoggedIn } from "../events/account-logged-in";
import { AccountLoggedOut } from "../events/account-logged-out";
import { ServerStarted } from "../events/server-started";
import type { MfaLoginChallenge, SignInPasswordResult } from "../provider/auth";
import type { AuthStore } from "../stores/auth";
import type { FetchService } from "./fetch";
import {
  assertBrowserPasskey,
  createBrowserPasskey,
  type WebAuthnAuthenticationBeginPayload,
  type WebAuthnRegistrationBeginPayload,
} from "../webauthn-browser";

@OnEvent(ApplicationFocused, (e) => e.onApplicationFocused)
@OnEvent(ServerStarted, (e) => e.onServerStarted)
export class AuthService extends Service {
  session = this.framework.createEntity(AuthSession);

  constructor(
    private readonly fetchService: FetchService,
    private readonly store: AuthStore,
    private readonly urlService: UrlService,
    private readonly dialogService: GlobalDialogService,
  ) {
    super();

    this.session.account$
      .pipe(
        map((a) => ({
          id: a?.id,
          account: a,
        })),
        distinctUntilChanged((a, b) => a.id === b.id), // only emit when the value changes
        skip(1), // skip the initial value
      )
      .subscribe(({ account }) => {
        if (account === null) {
          this.eventBus.emit(AccountLoggedOut, account);
        } else {
          this.eventBus.emit(AccountLoggedIn, account);
        }
        this.eventBus.emit(AccountChanged, account);
      });
  }

  onServerStarted() {
    this.session.revalidate();
  }

  onApplicationFocused() {
    this.session.revalidate();
  }

  async sendEmailMagicLink(
    email: string,
    verifyToken?: string,
    redirectUrl?: string, // url to redirect to after signed-in
    honeypot?: string,
  ) {
    track.$.$.auth.signIn({ method: "magic-link" });
    // Only native clients use `client_nonce` for magic-link/otp sign-in.
    // Web needs to keep cross-device magic-link compatibility.
    const magicLinkClientNonce = BUILD_CONFIG.isNative
      ? this.setClientNonce()
      : undefined;
    try {
      const scheme = this.urlService.getClientScheme();
      const magicLinkUrlParams = new URLSearchParams();
      if (redirectUrl) {
        magicLinkUrlParams.set("redirect_uri", redirectUrl);
      }
      if (scheme) {
        magicLinkUrlParams.set("client", scheme);
      }
      await this.fetchService.fetch("/api/auth/sign-in", {
        method: "POST",
        body: JSON.stringify({
          email,
          // we call it [callbackUrl] instead of [redirect_uri]
          // to make it clear the url is used to finish the sign-in process instead of redirect after signed-in
          callbackUrl: `/magic-link?${magicLinkUrlParams.toString()}`,
          client_nonce: magicLinkClientNonce,
          website: honeypot ?? "",
        }),
        headers: {
          "content-type": "application/json",
          ...(verifyToken ? this.captchaHeaders(verifyToken) : {}),
        },
      });
    } catch (e) {
      track.$.$.auth.signInFail({
        method: "magic-link",
        reason: UserFriendlyError.fromAny(e).name,
      });
      throw e;
    }
  }

  async signInMagicLink(email: string, token: string, byLink = true) {
    const method = byLink ? "magic-link" : "otp";
    try {
      await this.store.signInMagicLink(email, token);

      this.session.revalidate();
      track.$.$.auth.signedIn({ method });
    } catch (e) {
      track.$.$.auth.signInFail({
        method,
        reason: UserFriendlyError.fromAny(e).name,
      });
      throw e;
    }
  }

  async oauthPreflight(
    provider: OAuthProviderType,
    client: string,
    /** @deprecated*/ redirectUrl?: string,
  ): Promise<Record<string, string>> {
    // OAuth callback requires `client_nonce` for all clients (including web).
    const clientNonce = this.setClientNonce();
    try {
      const res = await this.fetchService.fetch("/api/oauth/preflight", {
        method: "POST",
        body: JSON.stringify({
          provider,
          client,
          redirect_uri: redirectUrl,
          client_nonce: clientNonce,
        }),
        headers: {
          "content-type": "application/json",
        },
      });

      return await res.json();
    } catch (e) {
      track.$.$.auth.signInFail({
        method: "oauth",
        provider,
        reason: UserFriendlyError.fromAny(e).name,
      });
      throw e;
    }
  }

  async signInOauth(code: string, state: string, provider: string) {
    try {
      const { redirectUri } = await this.store.signInOauth(
        code,
        state,
        provider,
      );

      this.session.revalidate();

      track.$.$.auth.signedIn({ method: "oauth", provider });
      return { redirectUri };
    } catch (e) {
      track.$.$.auth.signInFail({
        method: "oauth",
        provider,
        reason: UserFriendlyError.fromAny(e).name,
      });
      throw e;
    }
  }

  async createOpenAppSignInCode() {
    const res = await this.fetchService.fetch(
      "/api/auth/open-app/sign-in-code",
      {
        method: "POST",
      },
    );
    const body = (await res.json()) as { code?: string };

    if (!body.code) {
      throw new Error("Missing open-app sign-in code");
    }

    return body.code;
  }

  async signInOpenAppSignInCode(code: string) {
    await this.fetchService.fetch("/api/auth/open-app/sign-in", {
      method: "POST",
      body: JSON.stringify({ code }),
      headers: { "content-type": "application/json" },
    });

    this.session.revalidate();
  }

  async signInPassword(credential: {
    email: string;
    password: string;
    verifyToken?: string;
    honeypot?: string;
  }): Promise<SignInPasswordResult> {
    track.$.$.auth.signIn({ method: "password" });
    try {
      const result = await this.store.signInPassword(credential);
      if (result && "mfaRequired" in result && result.mfaRequired) {
        return result as MfaLoginChallenge;
      }
      this.session.revalidate();
      track.$.$.auth.signedIn({ method: "password" });
      return result;
    } catch (e) {
      track.$.$.auth.signInFail({
        method: "password",
        reason: UserFriendlyError.fromAny(e).name,
      });
      throw e;
    }
  }

  async verifyMfaChallenge(challengeToken: string, code: string) {
    await this.fetchService.fetch("/api/auth/mfa/verify", {
      method: "POST",
      body: JSON.stringify({ challengeToken, code }),
      headers: { "content-type": "application/json" },
    });
    this.session.revalidate();
    track.$.$.auth.signedIn({ method: "password" });
  }

  async beginMfaEnrollChallenge(challengeToken: string): Promise<{
    secret: string;
    otpauthUri: string;
    issuer: string;
  }> {
    const res = await this.fetchService.fetch(
      "/api/auth/mfa/enroll-challenge/begin",
      {
        method: "POST",
        body: JSON.stringify({ challengeToken }),
        headers: { "content-type": "application/json" },
      },
    );
    return (await res.json()) as {
      secret: string;
      otpauthUri: string;
      issuer: string;
    };
  }

  async confirmMfaEnrollChallenge(
    challengeToken: string,
    code: string,
  ): Promise<{ recoveryCodes: string[] }> {
    const res = await this.fetchService.fetch(
      "/api/auth/mfa/enroll-challenge/confirm",
      {
        method: "POST",
        body: JSON.stringify({ challengeToken, code }),
        headers: { "content-type": "application/json" },
      },
    );
    return (await res.json()) as { recoveryCodes: string[] };
  }

  async signInWithPasskey(options?: {
    email?: string;
    mfaChallengeToken?: string;
  }) {
    const beginRes = await this.fetchService.fetch(
      "/api/auth/webauthn/authenticate/begin",
      {
        method: "POST",
        body: JSON.stringify({
          email: options?.email || undefined,
          mfaChallengeToken: options?.mfaChallengeToken || undefined,
        }),
        headers: { "content-type": "application/json" },
      },
    );
    const beginPayload =
      (await beginRes.json()) as WebAuthnAuthenticationBeginPayload;
    const assertion = await assertBrowserPasskey(beginPayload);
    await this.fetchService.fetch("/api/auth/webauthn/authenticate/finish", {
      method: "POST",
      body: JSON.stringify(assertion),
      headers: { "content-type": "application/json" },
    });
    this.session.revalidate();
    track.$.$.auth.signedIn({});
  }

  async registerPasskey(label?: string): Promise<{
    id: string;
    label: string;
    aaguid: string | null;
    transports: string[];
    createdAt: string;
    lastUsedAt: string | null;
  }> {
    const beginRes = await this.fetchService.fetch(
      "/api/auth/webauthn/register/begin",
      {
        method: "POST",
        body: JSON.stringify({}),
        headers: { "content-type": "application/json" },
      },
    );
    const beginPayload =
      (await beginRes.json()) as WebAuthnRegistrationBeginPayload;
    const attestation = await createBrowserPasskey(beginPayload);
    const finishRes = await this.fetchService.fetch(
      "/api/auth/webauthn/register/finish",
      {
        method: "POST",
        body: JSON.stringify({
          ...attestation,
          label: label?.trim() || undefined,
        }),
        headers: { "content-type": "application/json" },
      },
    );
    return (await finishRes.json()) as {
      id: string;
      label: string;
      aaguid: string | null;
      transports: string[];
      createdAt: string;
      lastUsedAt: string | null;
    };
  }

  async signOut() {
    await this.store.signOut();
    this.store.setCachedAuthSession(null);
    this.session.revalidate();
  }

  async deleteAccount() {
    const res = await this.store.deleteAccount();
    this.store.setCachedAuthSession(null);
    this.session.revalidate();
    this.dialogService.open("deleted-account", {});
    return res;
  }

  checkUserByEmail(email: string) {
    return this.store.checkUserByEmail(email);
  }

  captchaHeaders(token: string) {
    return { "x-captcha-token": token };
  }

  private setClientNonce(): string {
    const nonce = nanoid();
    this.store.setClientNonce(nonce);
    return nonce;
  }
}
