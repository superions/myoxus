// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { CodegenPlugin } from "@graphql-codegen/plugin-helpers";

interface OperationsEmitterConfig {
  output: string;
}

type OperationsEmitterPlugin = CodegenPlugin<OperationsEmitterConfig>;

export const plugin: OperationsEmitterPlugin["plugin"];
export const validate: NonNullable<OperationsEmitterPlugin["validate"]>;
