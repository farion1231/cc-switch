import { execFileSync } from "node:child_process";
import {
  existsSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import picomatch from "picomatch";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

interface Step {
  id?: string;
  name: string;
  uses?: string;
  shell?: string;
  run: string;
  if?: string;
  env?: Record<string, string>;
  with: Record<string, string | number>;
}

interface MockPrFile {
  filename: string;
  previous_filename?: string | null;
  patch?: string | null;
}

const root = path.resolve(__dirname, "../..");
const workflow = parse(
  readFileSync(path.join(root, ".github/workflows/ci.yml"), "utf8"),
) as {
  on: { pull_request: { types?: string[] } };
  jobs: {
    changes: { outputs: Record<string, string>; steps: Step[] };
    backend: { if: string; steps: Step[] };
    "frontend-contracts": { if: string; steps: Step[] };
  };
};
const filterStep = workflow.jobs.changes.steps.find((s) => s.id === "filter")!;
const filters = parse(String(filterStep.with.filters)) as Record<
  string,
  string[]
>;
const scopeStep = workflow.jobs.changes.steps.find((s) => s.id === "scope")!;
const metadataStep = workflow.jobs.changes.steps.find(
  (s) => s.id === "pr_meta",
)!;
const affectedStep = workflow.jobs.changes.steps.find(
  (s) => s.id === "affected",
)!;
const commandStep = workflow.jobs.backend.steps.find((s) => s.id === "scope")!;
const cargoArgsStep = workflow.jobs.backend.steps.find(
  (s) => s.id === "cargo_args",
)!;

function parseKeyValues(filePath: string): Record<string, string> {
  if (!existsSync(filePath)) {
    return {};
  }
  const content = readFileSync(filePath, "utf8").trim();
  if (!content) {
    return {};
  }
  return Object.fromEntries(
    content.split("\n").map((line) => {
      const separator = line.indexOf("=");
      return [line.slice(0, separator), line.slice(separator + 1)];
    }),
  ) as Record<string, string>;
}

// Exercise the workflow's scripts and the same matcher as dorny/paths-filter.
// No copied scope implementation: these cases also cover job/step gate wiring.
function executeStep(step: Step, env: Record<string, string>, prefix = "") {
  const dir = mkdtempSync(path.join(tmpdir(), "cc-switch-ci-scope-"));
  const output = path.join(dir, "outputs");
  const envFile = path.join(dir, "env");
  try {
    execFileSync("bash", ["-e", "-c", `${prefix}\n${step.run}`], {
      cwd: root,
      env: {
        ...process.env,
        ...env,
        GITHUB_OUTPUT: output,
        GITHUB_ENV: envFile,
      },
      stdio: "pipe",
    });
    return parseKeyValues(output);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function runStep(step: Step, env: Record<string, string>) {
  return Object.fromEntries(
    Object.entries(executeStep(step, env)).map(([key, value]) => [
      key,
      value === "true",
    ]),
  );
}

// Strict `gh` mock: rejects `--slurp` combined with `--jq`/`--template` just like real `gh api`.
const MOCK_GH_SCRIPT = `gh() {
  local has_slurp=false
  local has_jq_or_template=false
  for arg in "$@"; do
    case "$arg" in
      --slurp) has_slurp=true ;;
      --jq|--jq=*|-q|--template|--template=*|-t) has_jq_or_template=true ;;
    esac
  done
  if [ "$has_slurp" = "true" ] && [ "$has_jq_or_template" = "true" ]; then
    echo "the --slurp option is not supported with --jq or --template" >&2
    return 1
  fi
  case "$*" in
    *"/files"*) cat "$MOCK_FILES_JSON_PATH"; return "\${MOCK_PATCH_STATUS:-0}" ;;
    *) cat "$MOCK_PR_JSON_PATH"; return "\${MOCK_LABEL_STATUS:-0}" ;;
  esac
}`;

function metadataFor(
  filesOrPatch: MockPrFile[] | string,
  env: Record<string, string> = {},
  options: {
    labels?: string[];
    changedFilesCount?: number;
    pages?: MockPrFile[][];
  } = {},
) {
  const dir = mkdtempSync(path.join(tmpdir(), "cc-switch-ci-meta-"));
  const output = path.join(dir, "outputs");
  const filesOut = path.join(dir, "pr-files.txt");
  const mockPrFile = path.join(dir, "mock-pr.json");
  const mockFilesFile = path.join(dir, "mock-files.json");

  const entries: MockPrFile[] =
    typeof filesOrPatch === "string"
      ? [
          {
            filename: "src-tauri/src/proxy/thinking_optimizer.rs",
            patch:
              filesOrPatch === "CC_SWITCH_MISSING_RUST_PATCH"
                ? null
                : filesOrPatch,
          },
        ]
      : filesOrPatch;

  // `gh api --paginate --slurp` returns an array of raw pages (`[[...], [...]]`).
  const pages: MockPrFile[][] = options.pages ?? [entries];
  const totalEntries = pages.reduce((sum, page) => sum + page.length, 0);
  const labels = options.labels ?? [];
  const changedFilesCount = options.changedFilesCount ?? totalEntries;
  writeFileSync(
    mockPrFile,
    JSON.stringify({ labels, changed_files: changedFilesCount }),
    "utf8",
  );
  writeFileSync(mockFilesFile, JSON.stringify(pages), "utf8");

  try {
    execFileSync(
      "bash",
      ["-e", "-c", `${MOCK_GH_SCRIPT}\n${metadataStep.run}`],
      {
        cwd: root,
        env: {
          ...process.env,
          GH_REPO: "example/repo",
          PR_NUMBER: "1",
          BACKEND_CHANGED: "true",
          MACOS_FULL_FILTER: "false",
          PR_FILES_OUT: filesOut,
          MOCK_PR_JSON_PATH: mockPrFile,
          MOCK_FILES_JSON_PATH: mockFilesFile,
          MOCK_LABEL_STATUS: "0",
          MOCK_PATCH_STATUS: "0",
          ...env,
          GITHUB_OUTPUT: output,
        },
        stdio: "pipe",
      },
    );
    const parsed = parseKeyValues(output);
    const changedFiles = existsSync(filesOut)
      ? readFileSync(filesOut, "utf8").split(/\r?\n/).filter(Boolean)
      : [];
    return {
      labels: parsed.labels,
      patch_touches_macos: parsed.patch_touches_macos,
      files_truncated: parsed.files_truncated,
      files_path: parsed.files_path,
      changedFiles,
    };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function scopeFor(
  files: string[],
  labels: string[] = [],
  event = "pull_request",
  patchTouchesMacos = false,
  filesTruncated = false,
) {
  const changed = ["pull_request", "push"].includes(event)
    ? Object.fromEntries(
        Object.entries(filters).map(([area, patterns]) => [
          area,
          String(files.some(picomatch(patterns, { dot: true }))),
        ]),
      )
    : {};
  return runStep(scopeStep, {
    EVENT_NAME: event,
    CHANGED_AREAS: JSON.stringify(changed),
    PR_LABELS: JSON.stringify(labels),
    PATCH_TOUCHES_MACOS: String(patchTouchesMacos),
    FILES_TRUNCATED: String(filesTruncated),
  });
}

function commandsFor(scope: Record<string, boolean>, os: string) {
  return runStep(commandStep, {
    RUNNER_OS: os,
    MACOS_FULL: String(scope.macos_full),
  });
}

const ordinaryBackend = ["src-tauri/src/proxy/thinking_optimizer.rs"];
const fullScope = {
  backend: true,
  macos_full: true,
  wsl: true,
};

describe("CI backend scope", () => {
  it("uses live labels before path gating without adding labeler-triggered runs", () => {
    expect(metadataStep.if).toBe("github.event_name == 'pull_request'");
    expect(scopeStep.env?.PR_LABELS).toBe(
      "${{ steps.pr_meta.outputs.labels || '[]' }}",
    );
    expect(workflow.on.pull_request.types ?? []).not.toContain("labeled");
    const metadata = metadataFor(
      "",
      {
        BACKEND_CHANGED: "false",
        MOCK_PATCH_STATUS: "1",
      },
      { labels: ["full-ci"] },
    );
    expect(scopeFor(["src/App.tsx"], JSON.parse(metadata.labels))).toEqual(
      fullScope,
    );
  });

  it("keeps ordinary backend PRs on the lighter platform checks", () => {
    const scope = scopeFor(ordinaryBackend);
    expect(scope).toEqual({
      backend: true,
      macos_full: false,
      wsl: false,
    });
    expect(commandsFor(scope, "Linux")).toEqual({
      run_clippy: true,
      run_tests: true,
      run_check_only: false,
    });
    expect(commandsFor(scope, "Windows")).toEqual({
      run_clippy: true,
      run_tests: true,
      run_check_only: false,
    });
    expect(commandsFor(scope, "macOS")).toEqual({
      run_clippy: false,
      run_tests: false,
      run_check_only: true,
    });
  });

  it.each([
    "src-tauri/src/lib.rs",
    "src-tauri/src/claude_desktop_config.rs",
    "src-tauri/src/services/dsh_account.rs",
    "src-tauri/tests/integration/profile_roundtrip.rs",
    "src-tauri/.config/nextest.toml",
    "src-tauri/Cargo.toml",
    "src-tauri/Cargo.lock",
    "src-tauri/build.rs",
    "rust-toolchain.toml",
    ".github/workflows/ci.yml",
    ".github/scripts/affected-crates.mjs",
  ])("upgrades platform checks for %s", (file) => {
    const scope = scopeFor([file]);
    expect(scope.backend).toBe(true);
    for (const os of ["macOS", "Windows"]) {
      expect(commandsFor(scope, os), os).toEqual({
        run_clippy: true,
        run_tests: true,
        run_check_only: false,
      });
    }
  });

  it.each([ordinaryBackend, ["src/App.tsx"], ["README.md"]])(
    "full-ci overrides path filtering for %j, including WSL",
    (...files) => {
      expect(scopeFor(files, ["full-ci"])).toEqual(fullScope);
    },
  );

  it.each([
    ["test:macos", true, false],
    ["test:windows", false, true],
  ] as const)(
    "%s can enable backend checks on a frontend-only PR",
    (label, macos, wsl) => {
      expect(scopeFor(["src/App.tsx"], [label])).toEqual({
        backend: true,
        macos_full: macos,
        wsl,
      });
    },
  );

  it("returns to path filtering after removing a label", () => {
    expect(scopeFor(["src/App.tsx"], ["full-ci"])).toEqual(fullScope);
    expect(scopeFor(["src/App.tsx"])).toEqual({
      backend: false,
      macos_full: false,
      wsl: false,
    });
    expect(scopeFor(ordinaryBackend, ["bug,full-ci"]).macos_full).toBe(false);
  });

  it.each([
    "src-tauri/crates/cc-switch-core/src/error.rs",
    "src-tauri/crates/cc-switch-core/src/sync_utils.rs",
  ])("keeps WSL checks enabled for moved core module %s", (file) => {
    const scope = scopeFor([file]);
    expect(scope.backend).toBe(true);
    expect(scope.wsl).toBe(true);
  });

  it.each(["push", "schedule", "workflow_dispatch"])(
    "%s runs all backend platform checks",
    (event) => {
      expect(scopeFor(ordinaryBackend, [], event)).toEqual(fullScope);
    },
  );

  it("still skips backend on a main push with no backend changes", () => {
    expect(scopeFor(["README.md"], [], "push").backend).toBe(false);
  });

  it("uses the resolved scope for the backend job and every WSL step", () => {
    for (const area of Object.keys(fullScope)) {
      expect(workflow.jobs.changes.outputs[area]).toBe(
        `\${{ steps.scope.outputs.${area} }}`,
      );
    }
    expect(workflow.jobs.backend.if).toBe(
      "needs.changes.outputs.backend == 'true'",
    );
    const wslSteps = workflow.jobs.backend.steps.filter((s) =>
      s.name.includes("WSL2"),
    );
    expect(wslSteps).toHaveLength(4);
    for (const step of wslSteps) {
      expect(step.if, step.name).toBe(
        "runner.os == 'Windows' && needs.changes.outputs.wsl == 'true'",
      );
    }
  });
});

describe("live PR metadata and macOS diff guard", () => {
  it("upgrades new macOS code outside the static path list", () => {
    const metadata = metadataFor('+#[cfg(target_os = "macos")]');
    expect(metadata.patch_touches_macos).toBe("true");
    const scope = scopeFor(
      ordinaryBackend,
      [],
      "pull_request",
      metadata.patch_touches_macos === "true",
    );
    expect(commandsFor(scope, "macOS").run_tests).toBe(true);
  });

  it("consumes a large diff without a grep SIGPIPE false negative", () => {
    expect(
      metadataFor(
        `+use objc2::rc::Retained;\n${"+ordinary change\n".repeat(6000)}`,
      ).patch_touches_macos,
    ).toBe("true");
  });

  it("keeps unrelated backend diffs on the lightweight macOS check", () => {
    expect(metadataFor("+ordinary change").patch_touches_macos).toBe("false");
  });

  it("upgrades when GitHub cannot provide a Rust patch", () => {
    expect(
      metadataFor("CC_SWITCH_MISSING_RUST_PATCH").patch_touches_macos,
    ).toBe("true");
  });

  it.each(["MOCK_LABEL_STATUS", "MOCK_PATCH_STATUS"])(
    "fails instead of silently downgrading when %s is nonzero",
    (key) => {
      expect(() => metadataFor("", { [key]: "1" })).toThrow();
    },
  );

  it("skips fetching PR files when full-ci label already forces full checks", () => {
    expect(
      metadataFor("", { MOCK_PATCH_STATUS: "1" }, { labels: ["full-ci"] })
        .patch_touches_macos,
    ).toBe("false");
  });

  it("fetches changed filenames once when static macOS filter matches, without scanning patches", () => {
    const metadata = metadataFor(
      [
        {
          filename: "src-tauri/src/tray.rs",
          previous_filename: "src-tauri/src/old_tray.rs",
          patch: '+#[cfg(target_os = "macos")]',
        },
      ],
      { MACOS_FULL_FILTER: "true" },
    );
    expect(metadata.patch_touches_macos).toBe("false");
    expect(metadata.files_truncated).toBe("false");
    expect(metadata.changedFiles).toEqual([
      "src-tauri/src/tray.rs",
      "src-tauri/src/old_tray.rs",
    ]);
  });

  it("flattens multi-page --paginate --slurp responses and detects macOS cfg on later pages", () => {
    const metadata = metadataFor(
      [],
      {},
      {
        pages: [
          [{ filename: "src-tauri/src/tray.rs", patch: "+ordinary change" }],
          [
            {
              filename: "src-tauri/src/new_mac_helper.rs",
              patch: '+#[cfg(target_os = "macos")]',
            },
          ],
        ],
      },
    );
    expect(metadata.files_truncated).toBe("false");
    expect(metadata.patch_touches_macos).toBe("true");
    expect(metadata.changedFiles).toEqual([
      "src-tauri/src/tray.rs",
      "src-tauri/src/new_mac_helper.rs",
    ]);
  });

  it("marks files_truncated when changed_files exceeds fetched entries and widens macOS and WSL scope", () => {
    expect(scopeStep.env?.FILES_TRUNCATED).toBe(
      "${{ steps.pr_meta.outputs.files_truncated || 'false' }}",
    );
    const metadata = metadataFor(
      [{ filename: "src-tauri/src/tray.rs", patch: "+ok" }],
      {},
      { changedFilesCount: 3005 },
    );
    expect(metadata.files_truncated).toBe("true");
    expect(
      scopeFor(
        ordinaryBackend,
        [],
        "pull_request",
        false,
        metadata.files_truncated === "true",
      ),
    ).toEqual(fullScope);
  });
});

describe("affected-crates CI wiring and weekly build timings", () => {
  it("triggers backend and macOS checks for workspace-wide Cargo and Clippy config files", () => {
    const matchesBackend = picomatch(filters.backend, { dot: true });
    const matchesFrontend = picomatch(filters.frontend, { dot: true });
    const matchesMacos = picomatch(filters.macos_full, { dot: true });
    const matchesWsl = picomatch(filters.wsl, { dot: true });

    expect(matchesBackend(".github/scripts/affected-crates.mjs")).toBe(true);
    expect(matchesFrontend(".github/scripts/affected-crates.mjs")).toBe(true);

    for (const file of [
      ".cargo/config.toml",
      "src-tauri/.cargo/config.toml",
      "clippy.toml",
      ".clippy.toml",
      "src-tauri/clippy.toml",
      "src-tauri/.clippy.toml",
    ]) {
      expect(matchesBackend(file), `backend:${file}`).toBe(true);
      expect(matchesMacos(file), `macos_full:${file}`).toBe(true);
    }
    expect(matchesWsl(".cargo/config.toml")).toBe(true);
    expect(matchesWsl("src-tauri/.cargo/config.toml")).toBe(true);
    expect(matchesBackend("rustfmt.toml")).toBe(true);
    expect(matchesBackend(".rustfmt.toml")).toBe(true);
  });

  it("exposes cargo_args and touches_tauri_shell outputs with safe workspace defaults", () => {
    expect(workflow.jobs.changes.outputs.cargo_args).toBe(
      "${{ steps.affected.outputs.cargo_args || '--workspace' }}",
    );
    expect(workflow.jobs.changes.outputs.touches_tauri_shell).toBe(
      "${{ steps.affected.outputs.touches_tauri_shell || 'true' }}",
    );

    const checkoutAffected = workflow.jobs.changes.steps.find(
      (s) => s.name === "Checkout for affected-crates analysis",
    );
    expect(checkoutAffected?.uses).toBe("actions/checkout@v6");
    expect(checkoutAffected?.if).toContain(
      "github.event_name == 'pull_request'",
    );
    expect(checkoutAffected?.if).toContain(
      "steps.scope.outputs.backend == 'true'",
    );
    expect(checkoutAffected?.if).toContain("full-ci");
  });

  it("runs pr_meta + affected-crates end-to-end against the real workspace", () => {
    const dir = mkdtempSync(path.join(tmpdir(), "cc-switch-ci-affected-e2e-"));
    try {
      const filesOut = path.join(dir, "pr-files.txt");
      const mockPrFile = path.join(dir, "pr.json");
      const mockFilesFile = path.join(dir, "files.json");
      writeFileSync(
        mockPrFile,
        JSON.stringify({ labels: [], changed_files: 1 }),
        "utf8",
      );
      writeFileSync(
        mockFilesFile,
        JSON.stringify([[{ filename: "src-tauri/src/tray.rs", patch: "+ok" }]]),
        "utf8",
      );

      const meta = executeStep(
        metadataStep,
        {
          GH_REPO: "example/repo",
          PR_NUMBER: "42",
          BACKEND_CHANGED: "true",
          MACOS_FULL_FILTER: "true",
          PR_FILES_OUT: filesOut,
          MOCK_PR_JSON_PATH: mockPrFile,
          MOCK_FILES_JSON_PATH: mockFilesFile,
        },
        MOCK_GH_SCRIPT,
      );
      expect(meta.files_truncated).toBe("false");
      expect(meta.files_path).toBe(filesOut);

      const rootOnly = executeStep(affectedStep, {
        EVENT_NAME: "pull_request",
        BACKEND_FILTER: "true",
        PR_LABELS: meta.labels,
        FILES_TRUNCATED: meta.files_truncated,
        PR_FILES_PATH: meta.files_path,
        WSL_ENABLED: "false",
      });
      expect(rootOnly.mode).toBe("packages");
      expect(rootOnly.cargo_args).toBe("-p cc-switch");
      expect(rootOnly.touches_tauri_shell).toBe("true");

      writeFileSync(
        filesOut,
        "src-tauri/crates/cc-switch-core/src/error.rs\n",
        "utf8",
      );
      const coreEdit = executeStep(affectedStep, {
        EVENT_NAME: "pull_request",
        BACKEND_FILTER: "true",
        PR_LABELS: "[]",
        FILES_TRUNCATED: "false",
        PR_FILES_PATH: filesOut,
        WSL_ENABLED: "false",
      });
      expect(coreEdit.touches_tauri_shell).toBe("true");
      expect(JSON.parse(coreEdit.packages)).toEqual(
        expect.arrayContaining(["cc-switch", "cc-switch-core"]),
      );
      expect(
        coreEdit.cargo_args === "--workspace" ||
          coreEdit.cargo_args.includes("-p cc-switch-core"),
      ).toBe(true);

      writeFileSync(filesOut, "src-tauri/Cargo.toml\n", "utf8");
      const rootManifestEdit = executeStep(affectedStep, {
        EVENT_NAME: "pull_request",
        BACKEND_FILTER: "true",
        PR_LABELS: "[]",
        FILES_TRUNCATED: "false",
        PR_FILES_PATH: filesOut,
        WSL_ENABLED: "false",
      });
      expect(rootManifestEdit.mode).toBe("workspace");
      expect(rootManifestEdit.cargo_args).toBe("--workspace");
      expect(rootManifestEdit.touches_tauri_shell).toBe("true");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it.each([
    ["non-PR push", { EVENT_NAME: "push" }],
    ["weekly schedule", { EVENT_NAME: "schedule" }],
    ["full-ci label", { PR_LABELS: '["full-ci"]' }],
    ["truncated file list", { FILES_TRUNCATED: "true" }],
    ["label-forced frontend PR", { BACKEND_FILTER: "false" }],
  ])("forces --workspace for %s", (_label, overrides) => {
    const result = executeStep(affectedStep, {
      EVENT_NAME: "pull_request",
      BACKEND_FILTER: "true",
      PR_LABELS: "[]",
      FILES_TRUNCATED: "false",
      PR_FILES_PATH: "",
      WSL_ENABLED: "false",
      ...overrides,
    });
    expect(result.cargo_args).toBe("--workspace");
    expect(result.touches_tauri_shell).toBe("true");
  });

  it("upgrades to --workspace when WSL is enabled but affected crates omit the Tauri shell", () => {
    const dir = mkdtempSync(path.join(tmpdir(), "cc-switch-ci-wsl-guard-"));
    try {
      const filesOut = path.join(dir, "pr-files.txt");
      writeFileSync(filesOut, "src-tauri/crates/leaf/src/lib.rs\n", "utf8");
      const result = executeStep(
        affectedStep,
        {
          EVENT_NAME: "pull_request",
          BACKEND_FILTER: "true",
          PR_LABELS: "[]",
          FILES_TRUNCATED: "false",
          PR_FILES_PATH: filesOut,
          WSL_ENABLED: "true",
        },
        `node() {
          if [ "$1" = ".github/scripts/affected-crates.mjs" ]; then
            out=""
            while [ "$#" -gt 0 ]; do
              if [ "$1" = "--github-output" ]; then
                out="$2"
                shift 2
              else
                shift
              fi
            done
            cat <<'EOF' >> "$out"
mode=packages
packages=["cc-switch-leaf"]
cargo_args=-p cc-switch-leaf
touches_tauri_shell=false
reason=affected crates via cc-switch-leaf
EOF
            return 0
          fi
          command node "$@"
        }`,
      );
      expect(result.cargo_args).toBe("--workspace");
      expect(result.touches_tauri_shell).toBe("true");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("validates cargo_args in backend job and uses bash arrays for clippy, check, and nextest", () => {
    expect(cargoArgsStep.env?.RAW_CARGO_ARGS).toBe(
      "${{ needs.changes.outputs.cargo_args || '--workspace' }}",
    );
    expect(executeStep(cargoArgsStep, { RAW_CARGO_ARGS: "" }).args).toBe(
      "--workspace",
    );
    expect(
      executeStep(cargoArgsStep, { RAW_CARGO_ARGS: "--workspace" }).args,
    ).toBe("--workspace");
    expect(
      executeStep(cargoArgsStep, {
        RAW_CARGO_ARGS: "-p cc-switch -p cc-switch-core",
      }).args,
    ).toBe("-p cc-switch -p cc-switch-core");

    for (const invalid of [
      "--workspace; rm -rf /",
      "-p ../evil",
      "-p cc-switch --all-features",
      "--all-targets",
    ]) {
      expect(() =>
        executeStep(cargoArgsStep, { RAW_CARGO_ARGS: invalid }),
      ).toThrow();
    }

    for (const stepName of ["Clippy", "Check macOS compilation", "Run tests"]) {
      const step = workflow.jobs.backend.steps.find((s) => s.name === stepName);
      expect(step, stepName).toBeDefined();
      expect(step?.shell, stepName).toBe("bash");
      expect(step?.run, stepName).toContain(
        'read -r -a cargo_args <<< "${CARGO_ARGS:---workspace}"',
      );
      expect(step?.run, stepName).toContain('"${cargo_args[@]}"');
    }
  });

  it("runs Cargo build timings report before nextest and uploads only on weekly schedule", () => {
    const steps = workflow.jobs.backend.steps;
    const timingsIdx = steps.findIndex(
      (s) => s.name === "Generate Cargo build timings report",
    );
    const uploadIdx = steps.findIndex(
      (s) => s.name === "Upload Cargo build timings report",
    );
    const runTestsIdx = steps.findIndex((s) => s.name === "Run tests");

    expect(timingsIdx).toBeGreaterThan(-1);
    expect(runTestsIdx).toBeGreaterThan(-1);
    expect(timingsIdx).toBeLessThan(runTestsIdx);
    expect(uploadIdx).toBe(timingsIdx + 1);

    const timingsStep = steps[timingsIdx];
    const uploadStep = steps[uploadIdx];

    const expectedIf =
      "github.event_name == 'schedule' && (runner.os == 'Linux' || runner.os == 'macOS')";
    expect(timingsStep?.if).toBe(expectedIf);
    expect(timingsStep?.run).toBe(
      "cargo test --manifest-path src-tauri/Cargo.toml --workspace --no-run --timings",
    );
    expect(uploadStep?.if).toBe(expectedIf);
    expect(uploadStep?.uses).toBe("actions/upload-artifact@v7");
    expect(uploadStep?.with).toEqual({
      name: "cargo-timings-${{ matrix.os }}",
      path: "src-tauri/target/cargo-timings/*.html",
      "retention-days": 30,
      "if-no-files-found": "warn",
    });
  });
});

function rustFiles(dir: string): string[] {
  const fullDir = path.join(root, dir);
  if (!existsSync(fullDir)) {
    return [];
  }
  return readdirSync(fullDir, { withFileTypes: true }).flatMap((entry) => {
    const file = `${dir}/${entry.name}`;
    return entry.isDirectory()
      ? rustFiles(file)
      : file.endsWith(".rs")
        ? [file]
        : [];
  });
}

describe("CI platform path coverage", () => {
  const sources = [
    ...rustFiles("src-tauri/src"),
    ...rustFiles("src-tauri/crates"),
    ...rustFiles("src-tauri/tests"),
  ].map((file) => ({
    file,
    source: readFileSync(path.join(root, file), "utf8"),
  }));

  it("runs the coverage check for Rust-only PRs, including new modules", () => {
    const matches = picomatch(filters.frontend_contracts, { dot: true });
    const matchesBackend = picomatch(filters.backend, { dot: true });
    expect(matches("src-tauri/src/new_platform_module.rs")).toBe(true);
    expect(matches("src-tauri/crates/cc-switch-core/src/lib.rs")).toBe(true);
    expect(matches("src-tauri/crates/cc-switch-core/Cargo.toml")).toBe(true);
    expect(matchesBackend("src-tauri/crates/cc-switch-core/src/lib.rs")).toBe(
      true,
    );
    expect(sources.filter(({ file }) => !matches(file))).toEqual([]);
    const job = workflow.jobs["frontend-contracts"];
    expect(job.if).toBe(
      "needs.changes.outputs.frontend_contracts == 'true' && needs.changes.outputs.frontend != 'true'",
    );
    for (const requiredTest of [
      "tests/config/ciWorkflow.test.ts",
      "tests/config/affectedCrates.test.ts",
      "tests/config/workspaceBoundary.test.ts",
    ]) {
      expect(
        job.steps.some((step) => step.run?.includes(requiredTest)),
        requiredTest,
      ).toBe(true);
    }
  });

  it("covers existing macOS code even when a diff does not include its cfg", () => {
    const matches = picomatch(filters.macos_full, { dot: true });
    const platform =
      /target_os\s*=\s*"macos"|target_vendor\s*=\s*"apple"|std::os::macos/;
    const uncovered = sources
      .filter(({ source }) => platform.test(source))
      .map(({ file }) => file)
      .filter((file) => !matches(file));
    expect(uncovered).toEqual([]);
  });
});
