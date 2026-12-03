// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Package-local ambient JSON module types so `tsc` does not parse all locale
 * JSON catalogs into literal object types. Strong translation key typing lives
 * exclusively in `i18n.gen.ts`.
 */
declare module "*i18n-completenesses.json" {
  const completenesses: Record<string, number>;
  export default completenesses;
}

declare module "*.json" {
  const resource: Record<string, string>;
  export default resource;
}
