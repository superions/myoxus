import { vi } from "vitest";

if (typeof window !== "undefined") {
  // No-op CustomElementRegistry stub for Happy-DOM unit tests that import
  // Virgultum or Core native Web Component modules without registering them.
  const customElements = {
    define: vi.fn(),
    get: vi.fn(),
    whenDefined: vi.fn(),
    upgrade: vi.fn(),
  };
  vi.stubGlobal("customElements", customElements);
}
