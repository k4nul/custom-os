{
  "schemaVersion": "1.0.0",
  "kind": "agent_map",
  "project": {
    "id": "custom-os",
    "root": ".",
    "developmentVersion": "0.2.0",
    "releaseStatus": "unreleased"
  },
  "map": {
    "managementIndex": "docs/management/INDEX.json",
    "architecture": "docs/management/ARCHITECTURE.json",
    "automation": "docs/management/AUTOMATION.json",
    "instructions": "docs/management/agent-instructions.json",
    "moduleManifestSchema": "schemas/custom-os-module.schema.json",
    "moduleLockSchema": "schemas/custom-os-lock.schema.json",
    "ciWorkflow": ".github/workflows/ci.yml",
    "releaseWorkflow": ".github/workflows/release.yml"
  },
  "contracts": {
    "configurationSchema": 2,
    "externalModuleManifestSchema": 2,
    "moduleLockSchema": 1,
    "moduleSdkPackageVersion": "0.2.0",
    "moduleSdkApiVersion": "1.0.0",
    "rustToolchain": "nightly-2026-07-20",
    "target": "x86_64-unknown-none",
    "bootMode": "uefi",
    "composition": "compile-time-static-registry",
    "externalModuleTrust": "untrusted-until-reviewed-then-admitted-as-unsandboxed-build-and-kernel-code"
  },
  "crates": [
    "crates/custom-os-cli",
    "crates/image-builder",
    "crates/kernel-core",
    "crates/module-api",
    "crates/module-package",
    "crates/module-sdk",
    "crates/os-config",
    "xtask"
  ],
  "commands": {
    "implementedSourceLifecycle": [
      "module install",
      "module lock",
      "module fetch",
      "module update",
      "module check",
      "module verify",
      "module graph",
      "module test"
    ],
    "requiredBeforeV0_2Release": [
      "module test",
      "build --locked",
      "build --offline",
      "build --reproducible",
      "migrate --check",
      "migrate"
    ],
    "statusSemantics": "implemented command presence is not release evidence; every required behavior must pass on the exact release commit"
  },
  "localOnly": [
    ".codex/",
    ".custom-os/",
    ".qemu/",
    "target/",
    "**/target/"
  ]
}
