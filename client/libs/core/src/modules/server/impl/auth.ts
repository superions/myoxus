import type { Framework } from "@myoxus/infra";

import { signOutSharedAuthSession } from "../auth-http";
import { AuthProvider } from "../provider/auth";
import { ServerScope } from "../scopes/server";
import { FetchService } from "../services/fetch";

export function configureDefaultAuthProvider(framework: Framework) {
  framework.scope(ServerScope).override(AuthProvider, (resolver) => {
    const fetchService = resolver.get(FetchService);
    return {
      async signInMagicLink(
        email: string,
        token: string,
        clientNonce?: string,
      ) {
        await fetchService.fetch("/api/auth/magic-link", {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
          },
          body: JSON.stringify({ email, token, client_nonce: clientNonce }),
        });
      },

      async signInOauth(
        code: string,
        state: string,
        _provider: string,
        clientNonce?: string,
      ) {
        const res = await fetchService.fetch("/api/oauth/callback", {
          method: "POST",
          body: JSON.stringify({ code, state, client_nonce: clientNonce }),
          headers: {
            "content-type": "application/json",
          },
        });
        return await res.json();
      },
      async signInPassword(credential: {
        email: string;
        password: string;
        verifyToken?: string;
        honeypot?: string;
      }) {
        const headers: Record<string, string> = {};

        if (credential.verifyToken) {
          headers["x-captcha-token"] = credential.verifyToken;
        }

        const { honeypot, ...rest } = credential;
        const body: Record<string, unknown> = { ...rest };
        body.website = honeypot ?? "";

        const res = await fetchService.fetch("/api/auth/sign-in", {
          method: "POST",
          body: JSON.stringify(body),
          headers: {
            "content-type": "application/json",
            ...headers,
          },
        });
        const data = (await res.json().catch(() => null)) as {
          mfaRequired?: boolean;
          challengeToken?: string;
          methods?: string[];
          enrollmentRequired?: boolean;
        } | null;
        if (data?.mfaRequired && data.challengeToken) {
          return {
            mfaRequired: true,
            challengeToken: data.challengeToken,
            methods: Array.isArray(data.methods) ? data.methods : [],
            enrollmentRequired: Boolean(data.enrollmentRequired),
          };
        }
        return { mfaRequired: false };
      },
      async signOut() {
        await signOutSharedAuthSession(fetchService.fetch);
      },
    };
  });
}
