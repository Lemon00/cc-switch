import { describe, expect, it, expectTypeOf } from "vitest";
import {
  APP_CAPABILITIES,
  APP_IDS,
  PROXY_APP_IDS,
  MODE_APP_IDS,
  STACK_APP_IDS,
  ADDITIVE_APP_IDS,
  EDITOR_VIEW_APP_IDS,
  MCP_APP_IDS,
  SKILLS_APP_IDS,
  NATIVE_PROVIDER_APP_IDS,
  type AppCapabilities,
  type ProxyAppId,
  type AdditiveAppId,
} from "@/config/appCapabilities";
import type { AppId } from "@/lib/api/types";
import fixture from "../fixtures/app-capabilities.json";

describe("application capability contract shared with Rust", () => {
  it("matches identities, default order and every declared capability", () => {
    expect(APP_IDS).toEqual(Object.keys(fixture));
    expect(APP_CAPABILITIES).toEqual(fixture);
    for (const [key, ids] of Object.entries({
      proxy: PROXY_APP_IDS,
      mode: MODE_APP_IDS,
      stack: STACK_APP_IDS,
      additive: ADDITIVE_APP_IDS,
      editorView: EDITOR_VIEW_APP_IDS,
      mcp: MCP_APP_IDS,
      skills: SKILLS_APP_IDS,
      nativeCatalog: NATIVE_PROVIDER_APP_IDS,
    })) {
      expect(ids).toEqual(
        APP_IDS.filter((id) => fixture[id][key as keyof AppCapabilities]),
      );
    }
  });
  it("retains narrowed IDs and rejects an incomplete declaration", () => {
    expectTypeOf<ProxyAppId>().toEqualTypeOf<
      "claude" | "codex" | "opencode" | "dsh" | "agy"
    >();
    expectTypeOf<AdditiveAppId>().toEqualTypeOf<"opencode" | "dsh">();
    const { agy: _agy, ...incomplete } = APP_CAPABILITIES;
    // @ts-expect-error A supported application may not silently lose its capabilities.
    const rejected: Record<AppId, AppCapabilities> = incomplete;
    expect(rejected).not.toHaveProperty("agy");
  });
});
