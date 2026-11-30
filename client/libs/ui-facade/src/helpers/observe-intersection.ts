// SPDX-License-Identifier: AGPL-3.0-or-later

type ObserveIntersection = {
  callback: (entry: IntersectionObserverEntry) => void;
  dispose: () => void;
};

type ObserveIntersectionOptions = {
  rootMargin?: string;
};

const sharedObservers = new Map<string, IntersectionObserver>();
const observerListeners = new WeakMap<
  IntersectionObserver,
  WeakMap<Element, ObserveIntersection[]>
>();

function getIntersectionObserver(rootMargin = ""): IntersectionObserver {
  const existing = sharedObservers.get(rootMargin);
  if (existing) {
    return existing;
  }

  const listenersMap = new WeakMap<Element, ObserveIntersection[]>();
  const observer = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        const listeners = listenersMap.get(entry.target) ?? [];
        for (const listener of listeners) {
          listener.callback(entry);
        }
      }
    },
    rootMargin ? { rootMargin } : undefined,
  );

  sharedObservers.set(rootMargin, observer);
  observerListeners.set(observer, listenersMap);
  return observer;
}

function removeListener(
  observer: IntersectionObserver,
  element: Element,
  listener: ObserveIntersection,
): void {
  const listenersMap = observerListeners.get(observer);
  if (!listenersMap) return;
  const listeners = listenersMap.get(element) ?? [];
  const nextListeners = listeners.filter((item) => item !== listener);

  if (nextListeners.length === 0) {
    observer.unobserve(element);
    listenersMap.delete(element);
    return;
  }

  listenersMap.set(element, nextListeners);
}

/**
 * Shares one IntersectionObserver per rootMargin across facade consumers while
 * keeping each element callback independently disposable. This avoids importing
 * the legacy component helper from product paths and keeps observer lifetime explicit.
 */
export function observeIntersection(
  element: Element,
  callback: ObserveIntersection["callback"],
  options?: ObserveIntersectionOptions,
): () => void {
  const observer = getIntersectionObserver(options?.rootMargin ?? "");
  const listenersMap = observerListeners.get(observer)!;
  const existingListeners = listenersMap.get(element) ?? [];
  const listener: ObserveIntersection = {
    callback,
    dispose: () => removeListener(observer, element, listener),
  };

  if (existingListeners.length === 0) {
    observer.observe(element);
  }

  listenersMap.set(element, [...existingListeners, listener]);

  return listener.dispose;
}
