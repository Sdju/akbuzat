import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { PLATFORM_PACKAGES, resolveBinary, buildEnv } = require("../lib/resolve.js");

test("AKBUZAT_BIN overrides platform package resolution", () => {
  const res = resolveBinary({
    platform: "freebsd",
    arch: "riscv64",
    env: { AKBUZAT_BIN: "/custom/akbuzat" },
  });
  assert.deepEqual(res, { binPath: "/custom/akbuzat", source: "env" });
});

test("resolves all 5 supported platform packages", () => {
  for (const [key, target] of Object.entries(PLATFORM_PACKAGES)) {
    const [platform, arch] = key.split(":");
    const fakePkgRoot = path.join("/fake/node_modules", ...target.pkg.split("/"));
    const res = resolveBinary({
      platform,
      arch,
      env: {},
      requireResolve: (specifier) => {
        assert.equal(specifier, `${target.pkg}/package.json`);
        return path.join(fakePkgRoot, "package.json");
      },
      existsSync: (p) => p === path.join(fakePkgRoot, target.bin),
    });
    assert.equal(res.source, "package");
    assert.equal(res.pkg, target.pkg);
    assert.equal(res.binPath, path.join(fakePkgRoot, target.bin));
  }
});

test("throws actionable error on unsupported platform", () => {
  assert.throws(
    () => resolveBinary({ platform: "freebsd", arch: "x64", env: {} }),
    /Unsupported platform for @akbuzat\/platform: freebsd\/x64/
  );
});

test("throws actionable error when optional platform package is missing", () => {
  assert.throws(
    () =>
      resolveBinary({
        platform: "linux",
        arch: "x64",
        env: {},
        requireResolve: () => {
          throw new Error("MODULE_NOT_FOUND");
        },
      }),
    /Could not locate optional platform package "@akbuzat\/platform-linux-x64"/
  );
});

test("throws actionable error when binary file inside platform package is missing", () => {
  assert.throws(
    () =>
      resolveBinary({
        platform: "darwin",
        arch: "arm64",
        env: {},
        requireResolve: () => "/fake/@akbuzat/platform-darwin-arm64/package.json",
        existsSync: () => false,
      }),
    /binary is missing/
  );
});

test("buildEnv populates bundled UI and extension dirs without overwriting user env", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "akbuzat-npm-test-"));
  try {
    fs.mkdirSync(path.join(tmp, "dist", "ui"), { recursive: true });
    fs.writeFileSync(path.join(tmp, "dist", "ui", "index.html"), "<html></html>");
    fs.mkdirSync(path.join(tmp, "dist", "extension"), { recursive: true });
    fs.writeFileSync(path.join(tmp, "dist", "extension", "manifest.json"), "{}");

    const envDefault = buildEnv({ packageRoot: tmp, env: {} });
    assert.equal(envDefault.AKBUZAT_UI_DIR, path.join(tmp, "dist", "ui"));
    assert.equal(envDefault.AKBUZAT_EXTENSION_DIR, path.join(tmp, "dist", "extension"));

    const envCustom = buildEnv({
      packageRoot: tmp,
      env: { AKBUZAT_UI_DIR: "/my/ui", AKBUZAT_EXTENSION_DIR: "/my/ext" },
    });
    assert.equal(envCustom.AKBUZAT_UI_DIR, "/my/ui");
    assert.equal(envCustom.AKBUZAT_EXTENSION_DIR, "/my/ext");
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});
