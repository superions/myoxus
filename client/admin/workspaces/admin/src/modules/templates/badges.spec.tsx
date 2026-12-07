/** @vitest-environment happy-dom */
import { describe, expect, test } from "vitest";

import {
  templateInstanceStateKind,
  templateJobKind,
  templateJobStateKind,
  templateProvisioningModeKind,
  templateRevisionStateKind,
  templateSelectionModeKind,
  templateSourceKind,
  templateStatusKind,
} from "./badges";

describe("template badges", () => {
  test("normalizes current GraphQL PascalCase enum values", () => {
    expect(templateStatusKind("Active")).toBe("active");
    expect(templateStatusKind("Disabled")).toBe("disabled");
    expect(templateStatusKind("Archived")).toBe("archived");
    expect(templateSourceKind("Builtin")).toBe("builtin");
    expect(templateSourceKind("Bundle")).toBe("bundle");
    expect(templateRevisionStateKind("Published")).toBe("published");
    expect(templateRevisionStateKind("Validated")).toBe("validated");
    expect(templateSelectionModeKind("PinnedRevision")).toBe("pinnedRevision");
    expect(templateSelectionModeKind("Published")).toBe("published");
    expect(templateProvisioningModeKind("SeedOnce")).toBe("seedOnce");
    expect(templateProvisioningModeKind("ManagedUntilLocalEdit")).toBe(
      "managedUntilLocalEdit",
    );
    expect(templateProvisioningModeKind("ManualUpdate")).toBe("manualUpdate");
    expect(templateInstanceStateKind("Ok")).toBe("ok");
    expect(templateInstanceStateKind("UpdateAvailable")).toBe(
      "updateAvailable",
    );
    expect(templateInstanceStateKind("Detached")).toBe("detached");
    expect(templateInstanceStateKind("Retired")).toBe("retired");
    expect(templateInstanceStateKind("Error")).toBe("error");
    expect(templateJobKind("Import")).toBe("import");
    expect(templateJobKind("Reconcile")).toBe("reconcile");
    expect(templateJobStateKind("Completed")).toBe("completed");
    expect(templateJobStateKind("Running")).toBe("running");
    expect(templateJobStateKind("Pending")).toBe("pending");
    expect(templateJobStateKind("Failed")).toBe("failed");
    expect(templateJobStateKind("Cancelled")).toBe("cancelled");
  });
});
