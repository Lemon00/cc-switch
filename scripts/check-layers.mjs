import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { parse } from "smol-toml";

const root = fileURLToPath(new URL("../", import.meta.url));
const relative = (file) => path.relative(root, file).split(path.sep).join("/");
const read = (file) => fs.readFileSync(path.resolve(root, file), "utf8");
const crates = ["crates/cc-switch-core", "crates/cc-switch-cli", "src-tauri"];

export function cargoEdges(dir, manifest) {
  const found = [];
  for (const table of [manifest, ...Object.values(manifest.target ?? {})]) {
    for (const kind of [
      "dependencies",
      "build-dependencies",
      "dev-dependencies",
    ]) {
      for (const [alias, spec] of Object.entries(table[kind] ?? {})) {
        const name = spec.package ?? alias;
        const local = spec.path && relative(path.resolve(root, dir, spec.path));
        if (
          (local && (local !== crates[0] || dir === crates[0])) ||
          (dir !== "src-tauri" &&
            /^(?:tauri(?:-|$)|wry$|cc-switch$|cc-switch-cli$)/.test(name))
        ) {
          found.push(`${dir}/Cargo.toml -> ${name} (${kind})`);
        }
      }
    }
  }
  return found;
}

export function imports(file, text) {
  const ast = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true);
  const result = [];
  for (const node of ast.statements) {
    if (!ts.isImportDeclaration(node) && !ts.isExportDeclaration(node))
      continue;
    if (
      !node.moduleSpecifier ||
      node.isTypeOnly ||
      node.importClause?.isTypeOnly
    )
      continue;
    const bindings = node.importClause?.namedBindings ?? node.exportClause;
    if (
      !node.importClause?.name &&
      bindings?.elements?.length &&
      bindings.elements.every((x) => x.isTypeOnly)
    )
      continue;
    result.push({ module: node.moduleSpecifier.text, dynamic: false });
  }
  function visit(node) {
    if (
      ts.isCallExpression(node) &&
      node.expression.kind === ts.SyntaxKind.ImportKeyword &&
      ts.isStringLiteral(node.arguments[0])
    ) {
      result.push({ module: node.arguments[0].text, dynamic: true });
    }
    ts.forEachChild(node, visit);
  }
  visit(ast);
  return result;
}

// Tarjan components. Report each cyclic edge, so a larger component cannot mask a new dependency.
export function cycleEdges(graph) {
  const index = new Map(),
    low = new Map(),
    stack = [],
    active = new Set(),
    found = [];
  function visit(file) {
    index.set(file, index.size);
    low.set(file, index.get(file));
    stack.push(file);
    active.add(file);
    for (const next of graph.get(file)) {
      if (!graph.has(next)) continue;
      if (!index.has(next)) {
        visit(next);
        low.set(file, Math.min(low.get(file), low.get(next)));
      } else if (active.has(next))
        low.set(file, Math.min(low.get(file), index.get(next)));
    }
    if (low.get(file) !== index.get(file)) return;
    const component = new Set();
    let next;
    do {
      next = stack.pop();
      active.delete(next);
      component.add(next);
    } while (next !== file);
    for (const from of component)
      for (const to of graph.get(from)) {
        if (component.has(to)) found.push(`${from} -> ${to}`);
      }
  }
  for (const file of graph.keys()) if (!index.has(file)) visit(file);
  return found;
}

function rendererEdges() {
  const config = ts.readConfigFile(
    path.join(root, "tsconfig.json"),
    ts.sys.readFile,
  );
  const { options, fileNames } = ts.parseJsonConfigFileContent(
    config.config,
    ts.sys,
    root,
  );
  const graph = new Map(),
    found = [];
  for (const filename of fileNames) {
    const file = relative(filename);
    if (
      !file.startsWith("src/") ||
      /(?:\.d|\.test|\.spec)\.tsx?$|\/__tests__\//.test(file)
    )
      continue;
    const edges = new Set();
    for (const entry of imports(file, read(file))) {
      if (
        entry.module.startsWith("@tauri-apps/") &&
        !file.startsWith("src/lib/api/") &&
        file !== "src/tray-panel/api.ts"
      ) {
        found.push(`${file} -> ${entry.module}`);
      }
      if (entry.dynamic || !/^(?:\.|@\/)/.test(entry.module)) continue;
      const target = ts.resolveModuleName(
        entry.module,
        filename,
        options,
        ts.sys,
      ).resolvedModule;
      if (target) edges.add(relative(target.resolvedFileName));
    }
    graph.set(file, edges);
  }
  return [...found, ...cycleEdges(graph)];
}

// Lexical source check, including inactive platform branches. Mask literals/comments before
// balancing braces in inline test modules so fixture code does not count as a production edge.
function productionRust(text) {
  let code = text.replace(
    /\/\/[^\n]*|\/\*[\s\S]*?\*\/|\br(#*)"[\s\S]*?"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\.|[^'\\\n])'/g,
    " ",
  );
  const test = /#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]/g;
  let m;
  while ((m = test.exec(code))) {
    let i = test.lastIndex,
      depth = 0;
    for (; i < code.length; i++) {
      if (code[i] === "{") depth++;
      else if (
        (code[i] === "}" && --depth === 0) ||
        (code[i] === ";" && !depth)
      ) {
        i++;
        break;
      }
    }
    code = code.slice(0, m.index) + " " + code.slice(i);
    test.lastIndex = m.index;
  }
  return code;
}
export function rustEdges(file, text) {
  if (/(?:\/tests\/|\/(?:tests(?:_\w+)?|\w+_tests)\.rs$)/.test(file)) return [];
  const code = productionRust(text),
    found = new Set();
  const add = (symbol) => found.add(`${file} -> ${symbol}`);
  if (
    file.startsWith("src-tauri/src/") &&
    !file.startsWith("src-tauri/src/commands/") &&
    !["src-tauri/src/lib.rs", "src-tauri/src/startup.rs"].includes(file)
  ) {
    for (const m of code.matchAll(
      /\bcommands\s*::\s*(\w+(?:::\w+)*|\{[^}]*\}|\*)/g,
    ))
      add("commands::" + m[1]);
    if (/\buse\s+crate::commands\s*(?:as\s+\w+\s*)?;/.test(code))
      add("commands");
  }
  if (file === "crates/cc-switch-core/src/runtime_hooks.rs") {
    for (const m of code.matchAll(
      /\b(?:StateFailoverExecutor|services|composition|AppState)\b/g,
    ))
      add(m[0]);
  }
  if (
    file === "crates/cc-switch-core/src/events.rs" &&
    /\bruntime_hooks\b/.test(code)
  )
    add("runtime_hooks");
  if (file.startsWith("crates/cc-switch-cli/src/")) {
    for (const m of code.matchAll(
      /\b(skill_state_write_guard|save_skill_repo|delete_skill_repo|save_provider)\s*\(/g,
    ))
      add(m[1]);
  }
  if (file.startsWith("src-tauri/src/")) {
    for (const m of code.matchAll(
      /\b(save_skill_repo|delete_skill_repo)\s*\(/g,
    ))
      add(m[1]);
  }
  if (file.startsWith("src-tauri/src/commands/")) {
    for (const m of code.matchAll(
      /\.\s*(add_to_failover_queue|update_proxy_config_for_app|set_config_snippet|set_config_snippet_cleared)\s*\(/g,
    ))
      add("db." + m[1]);
  }
  if (
    file.startsWith("src-tauri/src/services/") &&
    /\btray\s*::|\b(?:crate|super)\s*::\s*tray\b/.test(code)
  )
    add("tray");
  return [...found];
}
function* rustFiles(dir) {
  for (const ent of fs.readdirSync(path.resolve(root, dir), {
    withFileTypes: true,
  })) {
    const file = `${dir}/${ent.name}`;
    if (ent.isDirectory()) yield* rustFiles(file);
    else if (ent.name.endsWith(".rs")) yield file;
  }
}
export function violations() {
  const found = rendererEdges();
  for (const dir of crates) {
    found.push(...cargoEdges(dir, parse(read(`${dir}/Cargo.toml`))));
    for (const file of rustFiles(`${dir}/src`))
      found.push(...rustEdges(file, read(file)));
  }
  return [...new Set(found)].sort();
}
if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const baseline = JSON.parse(read("scripts/layer-exceptions.json"));
  const actual = new Set(violations());
  const errors = [...actual].filter((edge) => !baseline[edge]);
  for (const edge of Object.keys(baseline))
    if (!actual.has(edge)) errors.push(`Remove resolved exception: ${edge}`);
  if (errors.length) {
    console.error(errors.join("\n"));
    process.exitCode = 1;
  } else console.log(`Layer checks passed (${actual.size} documented edges).`);
}
