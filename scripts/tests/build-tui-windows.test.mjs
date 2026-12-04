import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const script = fileURLToPath(
  new URL("../build-tui-windows.ps1", import.meta.url),
);
const repo = resolve(dirname(script), "..");
const options = { skip: process.platform !== "win32" };

function run(t, parameters = "", exitCode = 0, missingTool = "") {
  const directory = mkdtempSync(join(tmpdir(), "cc-switch-tui-build-"));
  t.after(() => {
    assert.equal(dirname(directory), resolve(tmpdir()));
    rmSync(directory, { recursive: true, force: true });
  });
  for (const tool of ["gcc.exe", "g++.exe", "ar.exe", "windres.exe"]) {
    if (tool !== missingTool) writeFileSync(join(directory, tool), "");
  }
  const result = spawnSync(
    "powershell.exe",
    [
      "-NoProfile",
      "-NonInteractive",
      "-ExecutionPolicy",
      "Bypass",
      "-Command",
      `
function rustup {
    if ($args[0] -eq 'toolchain') {
        'stable-x86_64-pc-windows-gnu (default)'
        '1.95-x86_64-pc-windows-gnu'
    } else { 'rustc mock' }
    $global:LASTEXITCODE = 0
}
function cargo {
    $global:buildArgs = @($args)
    $global:buildDirectory = (Get-Location).Path
    $global:compiler = $env:CC
    $global:LASTEXITCODE = [int]$env:TUI_TEST_EXIT_CODE
}
$beforeDirectory = (Get-Location).Path
$beforeEnvironment = @{}
foreach ($name in @('PATH', 'CC', 'CXX', 'AR', 'RC', 'CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER')) {
    $beforeEnvironment[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
}
$failure = ''
try { & $env:TUI_TEST_SCRIPT -GnuBin $env:TUI_TEST_GNU_BIN ${parameters} }
catch { $failure = $_.Exception.Message }
$restored = $beforeDirectory -eq (Get-Location).Path
foreach ($name in $beforeEnvironment.Keys) {
    $restored = $restored -and ($beforeEnvironment[$name] -ceq [Environment]::GetEnvironmentVariable($name, 'Process'))
}
@{ arguments = $buildArgs; directory = $buildDirectory; compiler = $compiler; restored = $restored; failure = $failure } | ConvertTo-Json -Compress
`,
    ],
    {
      cwd: directory,
      env: {
        ...process.env,
        TUI_TEST_SCRIPT: script,
        TUI_TEST_GNU_BIN: directory,
        TUI_TEST_EXIT_CODE: String(exitCode),
      },
      encoding: "utf8",
      timeout: 20_000,
    },
  );
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr);
  const report = JSON.parse(result.stdout.trim().split(/\r?\n/).at(-1));
  assert.equal(report.restored, true, result.stdout);
  return { report, output: result.stdout, directory };
}

test(
  "Windows TUI script builds only the locked CLI target from any directory",
  options,
  (t) => {
    const { report, output, directory } = run(t);
    assert.equal(report.failure, "");
    assert.equal(report.directory, repo);
    assert.equal(report.compiler, join(directory, "gcc.exe"));
    assert.deepEqual(report.arguments, [
      "+stable-x86_64-pc-windows-gnu",
      "build",
      "--locked",
      "--manifest-path",
      join(repo, "crates/cc-switch-cli/Cargo.toml"),
      "--bin",
      "cc-switch-cli",
      "--target",
      "x86_64-pc-windows-gnu",
      "--target-dir",
      join(repo, "target/windows-gnu"),
      "--jobs",
      "2",
    ]);
    assert.match(output, /debug[\\/]cc-switch-cli\.exe/);
    assert.match(output, /--app codex tui/);
  },
);

test(
  "Windows TUI script forwards release, offline, jobs and pinned toolchain",
  options,
  (t) => {
    const { report, output } = run(
      t,
      "-Release -Offline -Jobs 3 -Toolchain 1.95-x86_64-pc-windows-gnu",
    );
    assert.equal(report.failure, "");
    assert.equal(report.arguments[0], "+1.95-x86_64-pc-windows-gnu");
    assert.deepEqual(report.arguments.slice(-4), [
      "--jobs",
      "3",
      "--release",
      "--offline",
    ]);
    assert.match(output, /release[\\/]cc-switch-cli\.exe/);
  },
);

test(
  "Windows TUI script surfaces cargo failure and restores environment",
  options,
  (t) => {
    const { report, output } = run(t, "", 42);
    assert.match(report.failure, /cargo exit code 42/);
    assert.doesNotMatch(output, /Built:|Run TUI:/);
  },
);

test(
  "Windows TUI script rejects missing native tools before building",
  options,
  (t) => {
    const { report } = run(t, "", 0, "windres.exe");
    assert.match(report.failure, /Missing MinGW tool:.*windres\.exe/);
    assert.equal(report.arguments, null);
  },
);

test(
  "Windows TUI script requires an installed GNU host toolchain",
  options,
  (t) => {
    for (const [toolchain, error] of [
      ["stable-x86_64-pc-windows-msvc", /GNU host toolchain/],
      ["missing-x86_64-pc-windows-gnu", /Toolchain not installed/],
    ]) {
      const { report } = run(t, `-Toolchain ${toolchain}`);
      assert.match(report.failure, error);
      assert.equal(report.arguments, null);
    }
  },
);
