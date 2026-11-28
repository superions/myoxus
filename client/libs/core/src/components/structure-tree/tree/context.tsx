import { createContext } from "react";

import type { NodeOperation } from "./types";

export interface StructureTreeContextData {
  level: number;
  operations?: NodeOperation[];
  registerChild: () => () => void;
}

export const StructureTreeContext =
  createContext<StructureTreeContextData | null>(null);
