import { describe, expect, it } from "vitest";
import {
  providerNeedsRouting,
  supportsFailover,
} from "@/utils/providerCapabilities";
import type { AppId } from "@/lib/api/types";
import type { Provider } from "@/types";
import cases from "../fixtures/provider-routing.json";

describe("provider routing rules shared with Rust", () => {
  it.each(cases)("$name", (entry) => {
    const app = entry.app as AppId;
    const provider = entry.provider as Provider;
    expect(providerNeedsRouting(app, provider)).toBe(entry.needsRouting);
    expect(supportsFailover(app, provider)).toBe(entry.failover);
  });
});
