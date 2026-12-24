// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Browser WebAuthn (FIDO2) credential encoding/decoding helpers wrapping
 * `navigator.credentials.{create,get}` with base64url transport payloads.
 */

export interface WebAuthnCredentialDescriptorPayload {
  type: "public-key";
  id: string;
  transports?: AuthenticatorTransport[];
}

export interface WebAuthnRegistrationBeginPayload {
  challengeId: string;
  challenge: string;
  rp: { id: string; name: string };
  user: { id: string; name: string; displayName: string };
  pubKeyCredParams: Array<{ type: "public-key"; alg: number }>;
  timeout: number;
  attestation: AttestationConveyancePreference;
  excludeCredentials: WebAuthnCredentialDescriptorPayload[];
  authenticatorSelection: {
    residentKey: ResidentKeyRequirement;
    userVerification: UserVerificationRequirement;
  };
}

export interface WebAuthnAuthenticationBeginPayload {
  challengeId: string;
  challenge: string;
  rpId: string;
  timeout: number;
  userVerification: UserVerificationRequirement;
  allowCredentials: WebAuthnCredentialDescriptorPayload[];
}

export function isWebAuthnSupported(): boolean {
  return (
    typeof window !== "undefined" &&
    window.PublicKeyCredential !== undefined &&
    typeof navigator !== "undefined" &&
    Boolean(navigator.credentials)
  );
}

export function base64UrlToBuffer(value: string): ArrayBuffer {
  const padded = value
    .replace(/-/g, "+")
    .replace(/_/g, "/")
    .padEnd(Math.ceil(value.length / 4) * 4, "=");
  const binary = atob(padded);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes.buffer;
}

export function bufferToBase64Url(buffer: ArrayBuffer): string {
  const bytes = new Uint8Array(buffer);
  let binary = "";
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary)
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/g, "");
}

export async function createBrowserPasskey(
  options: WebAuthnRegistrationBeginPayload,
): Promise<{
  challengeId: string;
  clientDataJSON: string;
  attestationObject: string;
  transports: string[];
}> {
  if (!isWebAuthnSupported()) {
    throw new Error("Passkeys are not supported in this browser");
  }
  const credential = (await navigator.credentials.create({
    publicKey: {
      challenge: base64UrlToBuffer(options.challenge),
      rp: options.rp,
      user: {
        id: base64UrlToBuffer(options.user.id),
        name: options.user.name,
        displayName: options.user.displayName,
      },
      pubKeyCredParams: options.pubKeyCredParams,
      timeout: options.timeout,
      attestation: options.attestation,
      excludeCredentials: options.excludeCredentials.map((item) => ({
        type: item.type,
        id: base64UrlToBuffer(item.id),
        transports: item.transports,
      })),
      authenticatorSelection: options.authenticatorSelection,
    },
  })) as PublicKeyCredential | null;

  if (!credential) {
    throw new Error("Passkey registration was cancelled");
  }
  const response = credential.response as AuthenticatorAttestationResponse;
  const transports =
    typeof response.getTransports === "function"
      ? response.getTransports()
      : [];

  return {
    challengeId: options.challengeId,
    clientDataJSON: bufferToBase64Url(response.clientDataJSON),
    attestationObject: bufferToBase64Url(response.attestationObject),
    transports,
  };
}

export async function assertBrowserPasskey(
  options: WebAuthnAuthenticationBeginPayload,
): Promise<{
  challengeId: string;
  credentialId: string;
  clientDataJSON: string;
  authenticatorData: string;
  signature: string;
  userHandle?: string;
}> {
  if (!isWebAuthnSupported()) {
    throw new Error("Passkeys are not supported in this browser");
  }
  const credential = (await navigator.credentials.get({
    publicKey: {
      challenge: base64UrlToBuffer(options.challenge),
      rpId: options.rpId,
      timeout: options.timeout,
      userVerification: options.userVerification,
      allowCredentials: options.allowCredentials.map((item) => ({
        type: item.type,
        id: base64UrlToBuffer(item.id),
        transports: item.transports,
      })),
    },
  })) as PublicKeyCredential | null;

  if (!credential) {
    throw new Error("Passkey authentication was cancelled");
  }
  const response = credential.response as AuthenticatorAssertionResponse;
  return {
    challengeId: options.challengeId,
    credentialId: bufferToBase64Url(credential.rawId),
    clientDataJSON: bufferToBase64Url(response.clientDataJSON),
    authenticatorData: bufferToBase64Url(response.authenticatorData),
    signature: bufferToBase64Url(response.signature),
    userHandle: response.userHandle
      ? bufferToBase64Url(response.userHandle)
      : undefined,
  };
}
