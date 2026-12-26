import { libraryLayers } from "@o-feod/oxlint-structure-plugin/presets";

/** Node/Bun runtime APIs are forbidden in browser-compatible core and client packages. */
const browserOnly = [
  {
    name: "browser-only-platform",
    imports: ["node:**", "bun", "bun:**"],
    allowedIn: [],
    message: "Server/runtime imports are forbidden in browser-compatible core and client modules",
  },
];

/** Direct /api/v1 HTTP & WS transport stays confined to operator-api. */
const operatorTransport = [
  {
    name: "operator-http-transport",
    literals: ["^/api/v1(/|$)"],
    allowedIn: ["packages/client/modules/operator-api/**"],
    message: "Use packages/client/modules/operator-api instead of hardcoding /api/v1 URLs",
  },
];

/** FEOD architecture policy for Akbuzat Client (modeled after Projector). */
/** @type {import("@o-feod/oxlint-structure-plugin").FeodConfig} */
export default {
  rootDefault: {
    ignore: [
      "**/node_modules/**",
      "**/package.json",
      "**/README.md",
      "**/LICENSE",
      "tests/**",
      "packages/*/tests/**",
      "scripts/**",
      "public/**",
      "dist/**",
      "**/*.config.*",
      "feod.config.mjs",
    ],
    layerDirs: { global: "globals" },
    layerAliases: {
      "@akbuzat/core": "packages/core",
      "@akbuzat/client": "packages/client",
    },
    imports: { computed: "forbid", unresolved: "forbid" },
    cycles: { modules: true, types: "include" },
    submodules: {
      visibility: "parent-only",
      parentImports: "public",
      childImportsParent: "implementation",
    },
    globals: { allowedFiles: ["**/*.d.ts"], localImports: "forbid" },
    modules: {
      publicEntries: ["index.ts"],
      requirePublicEntry: true,
      forbiddenNames: ["common", "shared", "utils"],
    },
    inventory: { uncovered: true },
    extra: {
      largeFiles: {
        thresholds: { default: 400, ".vue": 500 },
        files: {},
      },
    },
  },
  roots: {
    "packages/core": {
      layers: libraryLayers,
      dependencies: [],
      extra: { confine: [...browserOnly] },
    },
    "packages/client": {
      dependencies: ["packages/core"],
      transitModules: ["ui"],
      extra: { confine: [...browserOnly, ...operatorTransport] },
    },
  },
};
