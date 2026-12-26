// SPDX-License-Identifier: AGPL-3.0-or-later

import { formatAdminBytes } from "../../utils/locale-format";

export function formatBytes(bytes: number, language?: string): string {
  const normalized = Number.isFinite(bytes) ? Math.max(0, bytes) : 0;
  return formatAdminBytes(language, normalized);
}
