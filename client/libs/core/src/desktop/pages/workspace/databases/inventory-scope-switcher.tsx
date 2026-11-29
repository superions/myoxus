// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { MyoxusSegmentedControl } from "@myoxus/ui-facade";
import { useMemo } from "react";

export type DatabaseInventoryScope =
  "all" | "database" | "project" | "favorites";

export function DatabaseInventoryScopeSwitcher({
  onChange,
  value,
}: {
  onChange: (scope: DatabaseInventoryScope) => void;
  value: DatabaseInventoryScope;
}) {
  const t = useI18n();
  const data = useMemo(
    () => [
      {
        label: t["com.myoxus.database.index.scope.all"](),
        testId: "database-inventory-scope-all",
        value: "all",
      },
      {
        label: t["com.myoxus.database.template.category.database"](),
        testId: "database-inventory-scope-database",
        value: "database",
      },
      {
        label: t["com.myoxus.database.template.category.project"](),
        testId: "database-inventory-scope-project",
        value: "project",
      },
      {
        label: t.Favorites(),
        testId: "database-inventory-scope-favorites",
        value: "favorites",
      },
    ],
    [t],
  );

  return (
    <MyoxusSegmentedControl
      aria-label={t["com.myoxus.database.index.title"]()}
      data={data}
      data-myoxus-ui-role="database-inventory-toolbar-scope"
      layout="inline"
      onChange={(next) => onChange(next as DatabaseInventoryScope)}
      testId="database-inventory-scope"
      value={value}
    />
  );
}
