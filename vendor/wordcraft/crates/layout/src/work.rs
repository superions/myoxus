//! Step counting for linear-time layout tests (#3692) and bounded layout abort enforcement.
//!
//! Each walk that once ran again for every item it served counts the elements it looks at via
//! [`steps`]. When [`enter`] installs an active [`LayoutLimits`] budget on the calling thread,
//! [`steps`], [`record_page`], and [`aborted`] also enforce page, work-unit, and wall-clock caps
//! in-flight so hostile inputs fail closed before completing unbounded pagination.

use crate::{LayoutLimitError, LayoutLimits, now_ms};

#[cfg(test)]
thread_local! {
    /// The steps counted on this thread (layout runs on the thread that calls it).
    static STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Copy)]
enum AbortReason {
    Pages { pages: usize, max_pages: usize },
    Work { units: u64, max_units: u64 },
    Time { elapsed_ms: u64, max_ms: u64 },
}

impl AbortReason {
    fn into_error(self) -> LayoutLimitError {
        match self {
            AbortReason::Pages { pages, max_pages } => LayoutLimitError::PageCapExceeded { pages, max_pages },
            AbortReason::Work { units, max_units } => LayoutLimitError::WorkBudgetExceeded { units, max_units },
            AbortReason::Time { elapsed_ms, max_ms } => LayoutLimitError::TimeBudgetExceeded { elapsed_ms, max_ms },
        }
    }
}

#[derive(Clone, Copy, Default)]
struct ActiveBudget {
    active: bool,
    max_pages: Option<usize>,
    max_work_units: Option<u64>,
    work_units: u64,
    max_time_ms: Option<u64>,
    start_ms: f64,
    aborted: Option<AbortReason>,
}

impl ActiveBudget {
    fn check_time(&mut self) -> bool {
        if self.aborted.is_some() {
            return false;
        }
        if let Some(max_ms) = self.max_time_ms {
            let elapsed = (now_ms() - self.start_ms).max(0.0);
            let elapsed_ms = if elapsed.is_finite() { elapsed as u64 } else { u64::MAX };
            if max_ms == 0 || elapsed_ms > max_ms {
                self.aborted = Some(AbortReason::Time { elapsed_ms, max_ms });
                return false;
            }
        }
        true
    }

    fn charge(&mut self, n: u64) -> bool {
        if !self.active || self.aborted.is_some() {
            return self.aborted.is_none();
        }
        let prev = self.work_units;
        self.work_units = self.work_units.saturating_add(n);
        if let Some(max_units) = self.max_work_units
            && self.work_units > max_units
        {
            self.aborted = Some(AbortReason::Work { units: self.work_units, max_units });
            return false;
        }
        if self.max_time_ms.is_some() && ((prev >> 8) != (self.work_units >> 8) || self.max_time_ms == Some(0)) {
            return self.check_time();
        }
        true
    }
}

thread_local! {
    static BUDGET: std::cell::Cell<ActiveBudget> = const {
        std::cell::Cell::new(ActiveBudget {
            active: false,
            max_pages: None,
            max_work_units: None,
            work_units: 0,
            max_time_ms: None,
            start_ms: 0.0,
            aborted: None,
        })
    };
}

/// RAII guard installing `limits` on the current thread for one [`crate::layout_with_limits`] call.
pub(crate) struct BudgetGuard {
    prev: ActiveBudget,
}

impl Drop for BudgetGuard {
    fn drop(&mut self) {
        BUDGET.with(|b| b.set(self.prev));
    }
}

pub(crate) fn enter(limits: LayoutLimits) -> BudgetGuard {
    let active = limits.max_pages.is_some() || limits.max_work_units.is_some() || limits.max_time_ms.is_some();
    let next = ActiveBudget {
        active,
        max_pages: limits.max_pages,
        max_work_units: limits.max_work_units,
        work_units: 0,
        max_time_ms: limits.max_time_ms,
        start_ms: if limits.max_time_ms.is_some() { now_ms() } else { 0.0 },
        aborted: None,
    };
    let prev = BUDGET.with(|b| b.replace(next));
    BudgetGuard { prev }
}

/// Count `n` steps of a walk and enforce active work/time budgets.
#[inline(always)]
pub(crate) fn steps(n: usize) {
    #[cfg(test)]
    STEPS.with(|s| s.set(s.get().saturating_add(n as u64)));
    if n == 0 {
        return;
    }
    BUDGET.with(|cell| {
        let mut b = cell.get();
        if b.active {
            b.charge(n as u64);
            cell.set(b);
        }
    });
}

/// Check and record creating page `next_pages` (1-based count after pushing).
/// Returns `false` if the layout must abort immediately without pushing the page.
pub(crate) fn record_page(next_pages: usize) -> bool {
    BUDGET.with(|cell| {
        let mut b = cell.get();
        if !b.active {
            return true;
        }
        if b.aborted.is_some() {
            return false;
        }
        if let Some(max_pages) = b.max_pages
            && next_pages > max_pages
        {
            b.aborted = Some(AbortReason::Pages { pages: next_pages, max_pages });
            cell.set(b);
            return false;
        }
        if !b.check_time() || !b.charge(1) {
            cell.set(b);
            return false;
        }
        cell.set(b);
        true
    })
}

/// Check whether the active layout pass has already aborted (and verify wall-clock deadline).
#[inline(always)]
pub(crate) fn aborted() -> bool {
    BUDGET.with(|cell| {
        let mut b = cell.get();
        if !b.active {
            return false;
        }
        if b.aborted.is_none() && b.max_time_ms == Some(0) {
            b.check_time();
            cell.set(b);
        }
        b.aborted.is_some()
    })
}

/// Check wall-clock deadline and return whether the active layout has aborted.
pub(crate) fn check_deadline() -> bool {
    BUDGET.with(|cell| {
        let mut b = cell.get();
        if !b.active {
            return false;
        }
        b.check_time();
        cell.set(b);
        b.aborted.is_some()
    })
}

/// Return the abort error if the active budget tripped.
pub(crate) fn abort_error() -> Option<LayoutLimitError> {
    BUDGET.with(|cell| cell.get().aborted.map(AbortReason::into_error))
}

/// The steps `f` takes.
#[cfg(test)]
pub(crate) fn count(f: impl FnOnce()) -> u64 {
    let before = STEPS.with(std::cell::Cell::get);
    f();
    STEPS.with(std::cell::Cell::get).saturating_sub(before)
}
