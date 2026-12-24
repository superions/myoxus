// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { Box, Paper } from "@myoxus/ui-facade";
import { useMemo } from "react";

import { buildQrSvgData } from "./qr-svg";

/**
 * Client-local SVG QR renderer for TOTP `otpauth://` provisioning URIs.
 *
 * Uses a high-contrast dark-on-light quiet zone independent of app color scheme
 * so authenticator camera scanners read reliably in both Light and Dark themes,
 * with zero external requests or third-party scripts.
 */
export function TotpQrCode({
  uri,
  size = 196,
  ariaLabel,
}: {
  uri: string;
  size?: number;
  ariaLabel: string;
}) {
  const qr = useMemo(() => buildQrSvgData(uri), [uri]);

  return (
    <Paper withBorder p="xs" radius="md" display="inline-block">
      <Box w={size} h={size}>
        <svg
          xmlns="http://www.w3.org/2000/svg"
          viewBox={`0 0 ${qr.viewBoxSize} ${qr.viewBoxSize}`}
          width="100%"
          height="100%"
          role="img"
          aria-label={ariaLabel}
          shapeRendering="crispEdges"
          data-testid="totp-qr-svg"
        >
          <rect
            width={qr.viewBoxSize}
            height={qr.viewBoxSize}
            fill="var(--mantine-color-white)"
          />
          <path d={qr.pathData} fill="var(--mantine-color-black)" />
        </svg>
      </Box>
    </Paper>
  );
}
