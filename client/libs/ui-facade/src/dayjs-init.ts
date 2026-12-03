// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import dayjs from "dayjs";
import localeData from "dayjs/plugin/localeData";
import localizedFormat from "dayjs/plugin/localizedFormat";

/**
 * Installs shared Dayjs formatting plugins once at UI provider boot without
 * eagerly pulling the full `date-picker` and `@mantine/dates` runtime into the
 * initial bundle.
 */
dayjs.extend(localeData);
dayjs.extend(localizedFormat);
