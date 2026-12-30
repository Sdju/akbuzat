#!/usr/bin/env node
/**
 * Stages @akbuzat/platform and its platform-specific binary npm packages
 * (@akbuzat/platform-<os>-<arch>) into an output directory ready for `npm pack`
 * or `npm publish`.
 *
 * Usage:
 *   # Local build for the current OS/arch (uses target/release or target/debug):
 *   node scripts/npm-stage.mjs --local --pack
 *
 *   # CI release staging (expects <binaries-dir>/<os>-<arch>/akbuzat[.exe]):
 *   node scripts/npm-stage.mjs --all --version 0.1.0 --binaries-dir dist-bins --ui-dir apps/web/dist --out-dir artifacts/npm
 */

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..");

const { PLATFORM_PACKAGES } = require(
  path.join(REPO_ROOT, "npm", "platform", "lib", "resolve.js")
);

function parseArgs(argv) {
  const args = {
    local: false,
    all: false,
    pack: false,
    version: null,
    binary: null,
    binariesDir: null,
    uiDir: path.join(REPO_ROOT, "apps", "web", "dist"),
    extensionDir: path.join(REPO_ROOT, "apps", "extension"),
    outDir: path.join(REPO_ROOT, "artifacts", "npm"),
  };

  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    switch (flag) {
      case "--local":
        args.local = true;
        break;
      case "--all":
        args.all = true;
        break;
      case "--pack":
        args.pack = true;
        break;
      case "--version":
        args.version = argv[++i];
        break;
      case "--binary":
        args.binary = path.resolve(argv[++i]);
        break;
      case "--binaries-dir":
        args.binariesDir = path.resolve(argv[++i]);
        break;
      case "--ui-dir":
        args.uiDir = path.resolve(argv[++i]);
        break;
      case "--extension-dir":
        args.extensionDir = path.resolve(argv[++i]);
        break;
      case "--out-dir":
        args.outDir = path.resolve(argv[++i]);
        break;
      case "--help":
      case "-h":
        printHelp();
        process.exit(0);
      default:
        throw new Error(`Unknown argument: ${flag}`);
    }
  }

  return args;
}

function printHelp() {
  process.stdout.write(`Usage: node scripts/npm-stage.mjs [options]

Options:
  --local                 Stage only the current OS/arch platform package + @akbuzat/platform
  --all                   Require all 5 platform binaries in --binaries-dir
  --version <semver>      Package version (defaults to Cargo.toml workspace.package.version)
  --binary <path>         Path to akbuzat binary (with --local)
  --binaries-dir <dir>    Directory containing <os>-<arch>/akbuzat[.exe]
  --ui-dir <dir>          Built web UI directory (default: apps/web/dist)
  --extension-dir <dir>   Chromium extension directory (default: apps/extension)
  --out-dir <dir>         Staging output directory (default: artifacts/npm)
  --pack                  Run \`npm pack\` on staged packages into <out-dir>/tarballs
`);
}

function readCargoVersion() {
  const cargoToml = fs.readFileSync(path.join(REPO_ROOT, "Cargo.toml"), "utf8");
  const sectionMatch = cargoToml.match(
    /\[workspace\.package\][\s\S]*?^\s*version\s*=\s*"([^"]+)"/m
  );
  if (!sectionMatch) {
    throw new Error("Could not read [workspace.package] version from Cargo.toml");
  }
  return sectionMatch[1];
}

function normalizeVersion(raw) {
  return raw.startsWith("v") ? raw.slice(1) : raw;
}

function detectLocalBinary(binFileName) {
  const candidates = [
    path.join(REPO_ROOT, "target", "release", binFileName),
    path.join(REPO_ROOT, "target", "debug", binFileName),
  ];
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  }
  throw new Error(
    `No compiled binary found. Checked:\n  ${candidates.join("\n  ")}\n` +
      `Build with \`cargo build --release -p akbuzat\` or pass --binary <path>.`
  );
}

function makePlatformPackageJson(target, version) {
  const pkg = {
    name: target.pkg,
    version,
    description: `Prebuilt Akbuzat native binary for ${target.os}-${target.cpu}.`,
    license: "MIT",
    repository: {
      type: "git",
      url: "git+https://github.com/Sdju/akbuzat.git",
    },
    homepage: "https://github.com/Sdju/akbuzat#readme",
    bugs: {
      url: "https://github.com/Sdju/akbuzat/issues",
    },
    os: [target.os],
    cpu: [target.cpu],
    ...(target.libc ? { libc: target.libc } : {}),
    files: ["bin", "README.md"],
    publishConfig: {
      access: "public",
    },
  };
  return `${JSON.stringify(pkg, null, 2)}\n`;
}

function makePlatformReadme(target) {
  return `# ${target.pkg}

Prebuilt native binary for **Akbuzat** (\`${target.os}/${target.cpu}\`, Rust target \`${target.rustTarget}\`).

This package is installed automatically as an optional dependency of \`@akbuzat/platform\`.
You normally do not need to install it directly:

\`\`\`bash
npm install -g @akbuzat/platform
\`\`\`
`;
}

function stagePlatformPackage({ key, target, binaryPath, version, packagesDir }) {
  const slug = key.replace(":", "-");
  const pkgDir = path.join(packagesDir, `platform-${slug}`);
  const binDest = path.join(pkgDir, target.bin);

  fs.mkdirSync(path.dirname(binDest), { recursive: true });
  fs.copyFileSync(binaryPath, binDest);
  if (target.os !== "win32") {
    fs.chmodSync(binDest, 0o755);
  }

  fs.writeFileSync(
    path.join(pkgDir, "package.json"),
    makePlatformPackageJson(target, version),
    "utf8"
  );
  fs.writeFileSync(
    path.join(pkgDir, "README.md"),
    makePlatformReadme(target),
    "utf8"
  );

  return pkgDir;
}

function stageMainPackage({ version, uiDir, extensionDir, packagesDir }) {
  const srcDir = path.join(REPO_ROOT, "npm", "platform");
  const destDir = path.join(packagesDir, "platform");

  fs.mkdirSync(destDir, { recursive: true });
  fs.cpSync(path.join(srcDir, "bin"), path.join(destDir, "bin"), { recursive: true });
  fs.cpSync(path.join(srcDir, "lib"), path.join(destDir, "lib"), { recursive: true });
  fs.copyFileSync(path.join(srcDir, "README.md"), path.join(destDir, "README.md"));
  fs.chmodSync(path.join(destDir, "bin", "akbuzat.js"), 0o755);

  const pkgJson = JSON.parse(
    fs.readFileSync(path.join(srcDir, "package.json"), "utf8")
  );
  pkgJson.version = version;
  pkgJson.optionalDependencies = {};
  for (const target of Object.values(PLATFORM_PACKAGES)) {
    pkgJson.optionalDependencies[target.pkg] = version;
  }
  delete pkgJson.scripts;

  fs.writeFileSync(
    path.join(destDir, "package.json"),
    `${JSON.stringify(pkgJson, null, 2)}\n`,
    "utf8"
  );

  if (uiDir && fs.existsSync(path.join(uiDir, "index.html"))) {
    fs.cpSync(uiDir, path.join(destDir, "dist", "ui"), { recursive: true });
  } else {
    process.stderr.write(
      `[warn] Web UI assets not found at ${uiDir}; staging @akbuzat/platform without dist/ui\n`
    );
  }

  if (extensionDir && fs.existsSync(path.join(extensionDir, "manifest.json"))) {
    fs.cpSync(extensionDir, path.join(destDir, "dist", "extension"), {
      recursive: true,
    });
  } else {
    process.stderr.write(
      `[warn] Extension assets not found at ${extensionDir}; staging without dist/extension\n`
    );
  }

  return destDir;
}

function packDirectories(pkgDirs, tarballsDir) {
  fs.mkdirSync(tarballsDir, { recursive: true });
  const packed = [];
  for (const dir of pkgDirs) {
    const out = execFileSync(
      "npm",
      ["pack", "--pack-destination", tarballsDir],
      { cwd: dir, encoding: "utf8" }
    ).trim();
    const filename = out.split(/\r?\n/).pop();
    packed.push(path.join(tarballsDir, filename));
  }
  return packed;
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const version = normalizeVersion(args.version ?? readCargoVersion());
  const packagesDir = path.join(args.outDir, "packages");

  fs.rmSync(packagesDir, { recursive: true, force: true });
  fs.mkdirSync(packagesDir, { recursive: true });

  const stagedDirs = [];

  if (args.local) {
    const key = `${process.platform}:${process.arch}`;
    const target = PLATFORM_PACKAGES[key];
    if (!target) {
      throw new Error(`Current platform ${key} is not in PLATFORM_PACKAGES`);
    }
    const binName = path.basename(target.bin);
    const binaryPath = args.binary ?? detectLocalBinary(binName);
    if (!fs.existsSync(binaryPath)) {
      throw new Error(`Binary not found at ${binaryPath}`);
    }
    stagedDirs.push(
      stagePlatformPackage({ key, target, binaryPath, version, packagesDir })
    );
  } else {
    if (!args.binariesDir) {
      throw new Error("Pass either --local or --binaries-dir <dir>");
    }
    for (const [key, target] of Object.entries(PLATFORM_PACKAGES)) {
      const slug = key.replace(":", "-");
      const binName = path.basename(target.bin);
      const binaryPath = path.join(args.binariesDir, slug, binName);
      if (!fs.existsSync(binaryPath)) {
        if (args.all) {
          throw new Error(`Missing required binary for ${slug}: ${binaryPath}`);
        }
        process.stderr.write(`[skip] Binary not found for ${slug}: ${binaryPath}\n`);
        continue;
      }
      stagedDirs.push(
        stagePlatformPackage({ key, target, binaryPath, version, packagesDir })
      );
    }
    if (stagedDirs.length === 0) {
      throw new Error(`No platform binaries found in ${args.binariesDir}`);
    }
  }

  const mainPkgDir = stageMainPackage({
    version,
    uiDir: args.uiDir,
    extensionDir: args.extensionDir,
    packagesDir,
  });
  stagedDirs.push(mainPkgDir);

  process.stdout.write(`Staged ${stagedDirs.length} package(s) at version ${version}:\n`);
  for (const dir of stagedDirs) {
    process.stdout.write(`  - ${dir}\n`);
  }

  if (args.pack) {
    const tarballsDir = path.join(args.outDir, "tarballs");
    const packed = packDirectories(stagedDirs, tarballsDir);
    process.stdout.write(`Packed tarballs:\n`);
    for (const tgz of packed) {
      process.stdout.write(`  - ${tgz}\n`);
    }
  }
}

main();
