import { createIdentifier } from "@myoxus/infra";

export interface MfaLoginChallenge {
  mfaRequired: true;
  challengeToken: string;
  methods: string[];
  enrollmentRequired: boolean;
}

export type SignInPasswordResult =
  MfaLoginChallenge | { mfaRequired?: false } | void;

export interface AuthProvider {
  signInMagicLink(
    email: string,
    token: string,
    clientNonce?: string,
  ): Promise<void>;

  signInOauth(
    code: string,
    state: string,
    provider: string,
    clientNonce?: string,
  ): Promise<{ redirectUri?: string }>;

  signInPassword(credential: {
    email: string;
    password: string;
    verifyToken?: string;
    honeypot?: string;
  }): Promise<SignInPasswordResult>;

  signOut(): Promise<void>;
}

export const AuthProvider = createIdentifier<AuthProvider>("AuthProvider");
