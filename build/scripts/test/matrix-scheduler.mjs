// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Bounded two-phase scheduler for the test matrix runner.
//
// Phase 1 runs eligible read-only light-parallel guards concurrently up to
// maxParallel with captured output so logs never interleave and fast checks
// fail before slower suites start. Phase 2 executes all remaining suites
// strictly serially in their original selection order.

/**
 * Partition selected suites into a bounded parallel wave and a serial tail.
 *
 * When maxParallel <= 1, extra CLI args are present, or fewer than two
 * runnable light-parallel suites are selected, everything stays serial in its
 * original selection order.
 */
export function planExecutionPhases(
  selected,
  { maxParallel = 4, hasExtraArgs = false, isRunnable = () => true } = {},
) {
  if (hasExtraArgs || maxParallel <= 1) {
    return {
      parallelWave: [],
      serialQueue: [...selected],
      effectiveMaxParallel: 1,
    };
  }

  const parallelCandidates = selected.filter(
    (suite) => suite.execution_class === "light-parallel" && isRunnable(suite),
  );
  if (parallelCandidates.length < 2) {
    return {
      parallelWave: [],
      serialQueue: [...selected],
      effectiveMaxParallel: 1,
    };
  }

  const parallelIds = new Set(parallelCandidates.map((suite) => suite.id));
  const serialQueue = selected.filter((suite) => !parallelIds.has(suite.id));

  return {
    parallelWave: parallelCandidates,
    serialQueue,
    effectiveMaxParallel: Math.min(maxParallel, parallelCandidates.length),
  };
}

/**
 * Execute a selected suite list using the two-phase bounded scheduler.
 *
 * Callers supply pure hooks so the runner and self-checks share exact policy:
 * - executeSuite(suite, { buffered }): runs one suite and returns its result
 * - classifyResult(result, suite): returns { exitCode, shouldContinue }
 * - onSuiteStart(suite, { buffered }): optional hook called right before serial start
 * - onSuiteComplete(suite, result, { buffered }): called when a suite finishes
 */
export async function executePlannedSuites(
  selected,
  {
    maxParallel = 4,
    hasExtraArgs = false,
    isRunnable = () => true,
    executeSuite,
    classifyResult,
    onSuiteStart = () => {},
    onSuiteComplete = () => {},
  },
) {
  const plan = planExecutionPhases(selected, {
    maxParallel,
    hasExtraArgs,
    isRunnable,
  });
  const results = [];
  let exitCode = 0;
  let aborted = false;

  if (plan.parallelWave.length > 0) {
    let nextIndex = 0;
    const worker = async () => {
      while (!aborted && nextIndex < plan.parallelWave.length) {
        const currentIndex = nextIndex;
        nextIndex += 1;
        const suite = plan.parallelWave[currentIndex];
        const result = await executeSuite(suite, { buffered: true });
        results.push(result);
        onSuiteComplete(suite, result, { buffered: true });
        const policy = classifyResult(result, suite);
        if (policy.exitCode !== 0 && exitCode === 0) {
          exitCode = policy.exitCode;
        } else if (
          policy.exitCode !== 0 &&
          exitCode === 125 &&
          policy.exitCode !== 125
        ) {
          // Product failures always take precedence over strict runtime-budget failures.
          exitCode = policy.exitCode;
        }
        if (!policy.shouldContinue) {
          aborted = true;
        }
      }
    };

    const workers = Array.from({ length: plan.effectiveMaxParallel }, () =>
      worker(),
    );
    await Promise.all(workers);
  }

  if (!aborted) {
    for (const suite of plan.serialQueue) {
      onSuiteStart(suite, { buffered: false });
      const result = await executeSuite(suite, { buffered: false });
      results.push(result);
      onSuiteComplete(suite, result, { buffered: false });
      const policy = classifyResult(result, suite);
      if (policy.exitCode !== 0 && exitCode === 0) {
        exitCode = policy.exitCode;
      } else if (
        policy.exitCode !== 0 &&
        exitCode === 125 &&
        policy.exitCode !== 125
      ) {
        exitCode = policy.exitCode;
      }
      if (!policy.shouldContinue) {
        break;
      }
    }
  }

  return {
    plan,
    results,
    exitCode,
  };
}
