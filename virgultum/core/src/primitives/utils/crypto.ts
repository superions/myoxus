import { toBase64 } from "lib0/buffer.js";
import { digest } from "lib0/hash/sha256";

/**
 * Generates an RFC 4122 v4 UUID using `crypto.getRandomValues`.
 *
 * `crypto.randomUUID()` is restricted to secure browser contexts and throws on
 * plain non-local HTTP origins; `getRandomValues` remains available there with
 * identical entropy.
 */
export function createUuidV4(): string {
  const bytes = globalThis.crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0"));
  return [
    hex.slice(0, 4).join(""),
    hex.slice(4, 6).join(""),
    hex.slice(6, 8).join(""),
    hex.slice(8, 10).join(""),
    hex.slice(10).join(""),
  ].join("-");
}

/**
 * Computes a lowercase hex SHA-256 digest for static content integrity checks.
 * Falls back to `lib0/hash/sha256` when `crypto.subtle` is absent on plain HTTP.
 */
export async function sha256Hex(
  input: ArrayBuffer | Uint8Array,
): Promise<string> {
  const bytes = input instanceof Uint8Array ? input : new Uint8Array(input);
  const hash =
    globalThis.crypto?.subtle === undefined
      ? digest(bytes)
      : new Uint8Array(
          await globalThis.crypto.subtle.digest(
            "SHA-256",
            new Uint8Array(bytes),
          ),
        );
  return Array.from(hash, (value) => value.toString(16).padStart(2, "0")).join(
    "",
  );
}

export async function sha(input: ArrayBuffer): Promise<string> {
  const hash =
    globalThis.crypto?.subtle === undefined // crypto.subtle is not available without a secure context (HTTPS)
      ? digest(new Uint8Array(input))
      : await globalThis.crypto.subtle.digest("SHA-256", input);

  // faster conversion from ArrayBuffer to base64 in browser
  return toBase64(new Uint8Array(hash)).replace(/\+/g, "-").replace(/\//g, "_");
}
