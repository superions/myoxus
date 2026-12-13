// SPDX-License-Identifier: AGPL-3.0-or-later
import { X509Certificate } from "node:crypto";
import { readFileSync } from "node:fs";
import { validateServerInfo } from "./verify-electron-product-flow-evidence.mjs";

const { MYOXUS_PRODUCT_STACK_ID: id, MYOXUS_API_URL: origin } = process.env;
const url = new URL(origin);
const certificate = new X509Certificate(
  readFileSync(process.env.NODE_EXTRA_CA_CERTS),
);
if (
  !/^myoxus-product-[1-9]\d*-[0-9a-f]{16}$/.test(id) ||
  origin !== process.env.MYOXUS_FRONTEND_URL ||
  url.protocol !== "https:" ||
  url.origin !== origin ||
  !/^(10\.|172\.(1[6-9]|2\d|3[01])\.|192\.168\.)/.test(url.hostname) ||
  !certificate.checkIP(url.hostname) ||
  certificate.subject !== "CN=" + id
)
  throw new Error("Expected run-owned internal HTTPS origin");

for (const path of ["/ready", "/", "/info"]) {
  const response = await fetch(origin + path, {
    redirect: "error",
    signal: AbortSignal.timeout(15000),
  });
  if (
    !response.ok ||
    response.headers.get("X-Myoxus-Test-Environment-Id") !== id
  )
    throw new Error(
      "Desktop fixture readiness or identity mismatch: " +
        path +
        " HTTP " +
        response.status,
    );
  if (path === "/info") {
    const info = await response.json();
    const { flavor, initialized, version } = info;
    validateServerInfo({ flavor, initialized, version }, "internal fixture");
    if (info.base_url !== origin) throw new Error("Unexpected server origin");
  } else await response.body.cancel();
}
