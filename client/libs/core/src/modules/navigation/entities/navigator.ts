import { Entity, LiveData } from "@myoxus/infra";
import type { Location } from "react-router";
import { Observable, switchMap } from "rxjs";

import type { WorkbenchService } from "../../workbench";

export class Navigator extends Entity {
  constructor(private readonly workbenchService: WorkbenchService) {
    super();
  }

  private readonly history$ = this.workbenchService.workbench.activeView$.map(
    (view) => view.history,
  );

  private readonly location$ = LiveData.from(
    this.history$.pipe(
      switchMap(
        (history) =>
          new Observable<{ index: number; entries: Location[] }>(
            (subscriber) => {
              subscriber.next({
                index: history.index,
                entries: history.entries,
              });
              return history.listen(() => {
                subscriber.next({
                  index: history.index,
                  entries: history.entries,
                });
              });
            },
          ),
      ),
    ),
    { index: 0, entries: [] },
  );

  readonly backable$ = this.location$.map(
    ({ index, entries }) => index > 0 && entries.length > 1,
  );

  readonly forwardable$ = this.location$.map(
    ({ index, entries }) => index < entries.length - 1,
  );

  back() {
    if (
      BUILD_CONFIG.isElectron ||
      this.backable$.value ||
      this.workbenchService.workbench.views$.value.length > 1
    ) {
      if (this.backable$.value) {
        this.history$.value.back();
      }
    } else {
      window.history.back();
    }
  }

  forward() {
    if (
      BUILD_CONFIG.isElectron ||
      this.forwardable$.value ||
      this.workbenchService.workbench.views$.value.length > 1
    ) {
      if (this.forwardable$.value) {
        this.history$.value.forward();
      }
    } else {
      window.history.forward();
    }
  }
}
