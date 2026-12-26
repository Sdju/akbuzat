import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createConfig } from "@o-feod/oxlint-structure-plugin/configs";
import feodConfig from "../feod.config.mjs";

const projectRoot = fileURLToPath(new URL("..", import.meta.url));
const vitePlusRequire = createRequire(import.meta.resolve("vite-plus/package.json"));
const oxlintBin = join(dirname(vitePlusRequire.resolve("oxlint/package.json")), "bin", "oxlint");
const plugin = fileURLToPath(import.meta.resolve("@o-feod/oxlint-structure-plugin"));
const projectPlugin = fileURLToPath(new URL("./lint/akbuzat-plugin.mjs", import.meta.url));
const projectRules = {
  "akbuzat/no-direct-icon-import": "error",
  "akbuzat/no-vue-style-src": "error",
};
const ownedPrefixes = ["feod-structure(", "akbuzat("];

export function checkFeod({ rootDir = projectRoot, config = feodConfig } = {}) {
  const run = prepare(rootDir, config);
  if (!run) return [];
  try {
    const result = spawnSync(process.execPath, [oxlintBin, ...run.args], {
      cwd: rootDir,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      windowsHide: true,
    });
    if (result.error) throw result.error;
    return diagnosticsOf(result.status, result.stdout, result.stderr, result.signal);
  } finally {
    rmSync(run.directory, { recursive: true, force: true });
  }
}

export function checkFeodAsync({
  rootDir = projectRoot,
  config = feodConfig,
  timeoutMs = 60_000,
} = {}) {
  const run = prepare(rootDir, config);
  if (!run) return Promise.resolve([]);
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [oxlintBin, ...run.args], {
      cwd: rootDir,
      stdio: ["ignore", "pipe", "pipe"],
      windowsHide: true,
    });
    let stdout = "";
    let stderr = "";
    let settled = false;
    const finish = (action) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      rmSync(run.directory, { recursive: true, force: true });
      action();
    };
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      finish(() => reject(new Error(`oxlint did not finish within ${timeoutMs / 1000}s`)));
    }, timeoutMs);
    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    child.on("error", (error) => finish(() => reject(error)));
    child.on("close", (status, signal) =>
      finish(() => {
        try {
          resolve(diagnosticsOf(status, stdout, stderr, signal));
        } catch (error) {
          reject(error);
        }
      }),
    );
  });
}

function prepare(rootDir, config) {
  const feod = createConfig(config, { rootDir });
  const roots = Object.keys(config.roots).filter((root) => existsSync(join(rootDir, root)));
  if (!roots.length) return undefined;
  const directory = mkdtempSync(join(tmpdir(), "akbuzat-feod-"));
  const file = join(directory, "oxlint.json");
  writeFileSync(
    file,
    JSON.stringify({
      categories: { correctness: "off" },
      jsPlugins: [
        { name: "feod-structure", specifier: plugin },
        { name: "akbuzat", specifier: projectPlugin },
      ],
      rules: { ...feod.rules, ...projectRules },
    }),
  );
  return { directory, args: ["--threads=1", "-c", file, "-f", "json", ...roots] };
}

function diagnosticsOf(status, stdout, stderr, signal) {
  let diagnostics;
  try {
    diagnostics = JSON.parse(stdout).diagnostics;
  } catch {
    throw new Error(`oxlint failed (${signal ?? status}): ${stderr || stdout}`);
  }
  return diagnostics
    .filter((item) => ownedPrefixes.some((prefix) => item.code?.startsWith(prefix)))
    .map((item) => ({
      file: item.filename,
      rule: /^[a-z-]+\((.+)\)$/.exec(item.code)?.[1] ?? item.code,
      message: item.message,
    }));
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const errors = checkFeod();
  if (errors.length) {
    console.error(errors.map((item) => `${item.file}: ${item.message} [${item.rule}]`).join("\n"));
    process.exitCode = 1;
  } else {
    console.log("FEOD: boundaries, entries, cycles, size limits and project rules checked.");
  }
}
