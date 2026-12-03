import test from "node:test";
import assert from "node:assert/strict";
import {
  cargoEdges,
  imports,
  cycleEdges,
  rustEdges,
} from "../check-layers.mjs";

test("target-specific and renamed dependencies respect crate direction", () => {
  const target = (dependencies) => ({ target: { unix: { dependencies } } });
  assert.equal(
    cargoEdges("crates/cc-switch-core", target({ gui: { package: "tauri" } }))
      .length,
    1,
  );
  assert.equal(
    cargoEdges(
      "crates/cc-switch-core",
      target({ cli: { path: "../cc-switch-cli" } }),
    ).length,
    1,
  );
  assert.deepEqual(
    cargoEdges(
      "src-tauri",
      target({ core: { path: "../crates/cc-switch-core" } }),
    ),
    [],
  );
});
test("cycles use only static value edges", () => {
  const edges = (text) =>
    imports("fixture.ts", text)
      .filter((x) => !x.dynamic)
      .map((x) => x.module);
  const graph = new Map([
    ["a", edges('import {v} from "b"')],
    [
      "b",
      edges(
        'export { type T } from "a"; import type { U } from "a"; import("a");',
      ),
    ],
  ]);
  assert.deepEqual(cycleEdges(graph), []);
  graph.set("b", edges('export {v} from "a"'));
  assert.deepEqual(cycleEdges(graph).sort(), ["a -> b", "b -> a"]);
});
test("desktop reverse references, including Unix-only code but excluding test fixtures", () => {
  const edges = (code) => rustEdges("src-tauri/src/services/sample.rs", code);
  assert.equal(
    edges("#[cfg(unix)] fn run(){crate::commands::refresh()}").length,
    1,
  );
  assert.deepEqual(
    edges(
      "#[cfg(test)] mod tests {fn setup(){crate::commands::refresh()}} // commands::refresh",
    ),
    [],
  );
});
test("core port cannot know the executor or composition root", () => {
  const edges = (code) =>
    rustEdges("crates/cc-switch-core/src/runtime_hooks.rs", code);
  assert.ok(
    edges("use crate::services::failover::StateFailoverExecutor;").length,
  );
  assert.ok(edges("use crate::composition::hooks;").length);
  assert.deepEqual(edges("use crate::events::EventSink;"), []);
});

test("desktop services cannot call the tray to deliver refreshes", () => {
  const file = "src-tauri/src/services/usage_refresh.rs";
  assert.deepEqual(
    rustEdges(file, "crate::tray::schedule_tray_refresh(app);"),
    [`${file} -> tray`],
  );
  assert.deepEqual(rustEdges(file, "use crate::tray as presenter;"), [
    `${file} -> tray`,
  ]);
  assert.deepEqual(rustEdges(file, "on_cached(app);"), []);
});

test("IPC cannot write proxy parameters through a local database binding", () => {
  const file = "src-tauri/src/commands/proxy.rs";
  assert.deepEqual(
    rustEdges(
      file,
      "let db = &state.db; db.update_proxy_config_for_app(config).await?;",
    ),
    [`${file} -> db.update_proxy_config_for_app`],
  );
  assert.deepEqual(
    rustEdges(file, "ProxyService::save_app_parameters(&state, config).await"),
    [],
  );
});
