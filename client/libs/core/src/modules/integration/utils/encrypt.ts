export const isWebCryptoAvailable = (): boolean =>
  globalThis.crypto?.subtle !== undefined;

/**
 * Thrown when an optional integration requires WebCrypto (`crypto.subtle`)
 * for key derivation and the browser runs in an insecure non-local HTTP context.
 */
export class WebCryptoUnavailableError extends Error {
  constructor() {
    super(
      "WebCrypto (crypto.subtle) is unavailable outside a secure browser context (HTTPS).",
    );
    this.name = "WebCryptoUnavailableError";
  }
}

export async function encryptPBKDF2(
  source: string,
  secret = "affine",
  iterations = 100000,
) {
  if (!isWebCryptoAvailable()) {
    throw new WebCryptoUnavailableError();
  }
  const encoder = new TextEncoder();
  const keyMaterial = await crypto.subtle.importKey(
    "raw",
    encoder.encode(source),
    { name: "PBKDF2" },
    false,
    ["deriveBits"],
  );
  const salt = encoder.encode(secret);
  const derivedBits = await crypto.subtle.deriveBits(
    {
      name: "PBKDF2",
      hash: "SHA-256",
      salt,
      iterations,
    },
    keyMaterial,
    256,
  );
  return Array.from(new Uint8Array(derivedBits))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}
