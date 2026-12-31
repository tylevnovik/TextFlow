# AGENTS.md

## Project
Build TextFlow Studio, a native Rust desktop workbench for reproducible text preprocessing, text mining and local semantic analysis. Share the analysis engine with the standalone TextFlow Compute CLI.
The first shipping target is Windows, but the architecture must remain portable to macOS.
The product must be install-and-run without manual configuration of language runtimes or system dependencies.

## Starting a change
- Confirm the local branch, commit, worktrees, staged, unstaged and untracked work. Reuse a suitable idle checkout for serial work. Read-only work needs no new checkout. Give simultaneous writers separate checkouts, creating a worktree only when isolation is needed and none is available. A new worktree only inherits commits. Keep other tasks intact and never include their pending files in your commit.
- **Check the shared [project board](docs/architecture/board.md)** with `cargo xtask board` and inspect related tasks with `cargo xtask board show TF-001` (use the actual ID). Use a distinct `TEXTFLOW_AGENT` or `--agent` for each writer. Read-only questions do not need a task. Before the first source or documentation edit, identify the proposed write paths and run the dependency check below.
- **Before editing**, locate each owner on the [maintainer map](docs/architecture.md). From the checkout root run `cargo xtask architecture --for <package-or-path> ...` for all targets, e.g. `cargo xtask architecture --for crates/textflow-compute/src/passes.rs apps/native/src/coach`. Prefer the actual file or nearest existing directory. For shared files query the packages that read or produce them. Read the listed AGENTS.md files and follow the [preflight steps](docs/architecture/parallel.md#开工前检查). Repeat when scope or dependencies change.
- Check direct dependencies and reverse consumers, then trace affected indirect callers. Verify actual symbol uses and runtime links (worker protocol, files, caches, plugins, UI and coach receipts) against the [contracts](docs/architecture/contracts.md). Before the first edit, record the relevant dependencies and callers, intended write paths, shared interfaces and owners, and local and integration tests on the task or in the handoff without a separate approval step. A dependency does not grant write access.
- Claim an existing task with `cargo xtask board claim <ID> --if-version <N>` or register new work using `board add` with `--module`, repeated `--scope`, `--accept` and `--claim`. Check and coordinate outstanding predecessors, overlapping paths and shared symbols first. Change the reservation before expanding scope. Keep the same task when resuming work. Record milestones with `update`, blockers with `blocked`, and a handoff with `release`. Use `review` or `done` with actual evidence and the relevant `--commit`. Keep secrets, source records and personal paths out of the board. If the tool is unavailable, use the fallback in the board guide and report the unregistered work.
- If the query cannot run, explicitly note why, inspect the current manifests, source and guides manually and verify the affected edges when possible. Never treat a failed check as an empty graph or run `--write` to silence drift.
- Use the [dispatch template](docs/architecture/parallel.md#派工模板) to agree on the base, contract, checkout, local regressions and integration owner. Group related cards for serial work when they share costly builds. Assign one writer per shared symbol, manifest, lock or generated file. Reuse warm Cargo targets serially. Concurrent builds need separate targets. Always isolate temporary projects, outputs and writable application caches. Queue heavy builds, GPUI replays and hardware measurements.
- The task owner tests the affected package, regressions and relevant callers. Report the tested revision, fixtures, commands, failures and pending checks in `review`. The integrator runs the applicable suites once on the combined revision and records evidence on each covered task before `done`. For a standalone delivery the same person performs both roles. Recheck row order, units, precision, cancellation, partial publication, cache identity and archived results where affected.
- Keep the owning module's notes current. After changing workspace dependencies run `cargo xtask architecture`. Review any intended boundary change before regenerating the [direct graph](docs/architecture/dependencies.md) with `cargo xtask architecture --write`. Follow the [node contract guide](docs/node-catalog-schema.md) for node changes.

## Product Priorities
1. Stable shipping quality over flashy features
2. Project-based organization of data, workflows, dictionaries, and outputs
3. Reproducible preprocessing workflow
4. Rule auditability and run history
5. Responsive desktop UI
6. Compatibility with saved node-based workflows and the native graph editor

## Mandatory V1 Features
- Project management
- Corpus import from txt/csv/xlsx/json
- Metadata mapping with source profiles
- Main-text construction from one or multiple fields
- Cleaning and normalization workflow
- Tokenization with phrase preservation
- Dictionary center
- Stopword / synonym / standard term / exclusion handling
- Frequency statistics
- Term-document relations
- Term-year relations
- Co-occurrence analysis
- Basic clustering visualization
- Feature-term selection
- Keyword extraction
- Keyword clustering
- Institution-keyword and institution-topic analysis
- Export to CSV/XLSX/PNG/HTML
- Saved runs and logs

## Explicit Non-Goals for V1
- Cloud sync
- Multi-user collaboration
- Native mobile apps

## Architecture Rules
- Desktop shell and frontend: Rust in `apps/native`, GPUI and `gpui-liquid-glass`.
- Project storage and execution plans: `crates/textflow-core`. Shared Rust analysis, CPU kernels and file I/O live in the other workspace crates.
- Ship one Rust edition. The retired UI, engine and original build files in `deprecated/` are historical snapshots. Keep that directory outside all builds, local tests, CI and packaging.
- Preserve read-only legacy import and explicitly report unsupported nodes. Never execute retired plugins. New table plugins use the Rust/Wasm SDK.
- Separate UI, domain types, and execution engine cleanly
- Run local neural inference in `textflow-infer`. Use RTen on CPU by default. Ship all eight approved models read-only alongside Studio and Compute. Keep ONNX Runtime accelerators optional.
- Do not hardcode workflow logic into UI components
- Do not couple project file format to transient UI state
- Preserve the existing graph-based workflow schema, node ports, reproducible snapshots and historical artifacts.

## Guided Samples and Coach Overlay (精灵球)
- Follow [the first-use design](docs/first-use-design.md). Separate the purpose of the product, the workbench, the hands-on case and independent practice. Explain a field or a metric when the user encounters it. Keep learning actions visible and reversible. Do not abbreviate a real sequence by opening a hidden form or injecting a mapping from a lesson.
- On first open, introduce the workbench with a dismissible window-wide coach overlay. Use large type, one idea at a time, and arrows and spotlights measured from the live UI. Allow back, skip and replay. Introduce unfamiliar terms where they matter. Do not put a course picker or a list of unexplained commands in front of a beginner.
- Explain what Studio can do before offering a case. At each unfamiliar view in a guided case, orient the reader before asking for an action. Highlight one live area at a time, explain what changed, what the reader can ignore for now and why the next choice matters. Keep reading separate from executing. Respect reduced motion, allow direct interaction throughout and verify both wide and compact layouts.
- Use real, verifiable, redistributable material in every shipped example and demonstration. Document the source, edition, rights, transformations and identifiers. Teach a specific question, let the user inspect the original evidence, and distinguish a count from an interpretation. Never present synthetic test fixtures as examples.
- Keep TextFlow Studio a general-purpose analysis workbench. Do not add sample-only pages, controls, nodes, result views, execution paths or project fields to the workbench. New workbench features must also be useful with the coach off.
- Samples supply data, questions and exercises. Launch each guided sample in a fresh project using the standard editor, task handlers and stored artifacts. Keep learning progress in local preferences.
- Deliver all sample guidance through the coach overlay on the existing UI. Point to the real controls by their visible names, explain why the action matters and what to inspect, and let users perform it with the normal controls or shortcuts. Do not duplicate application actions in the overlay or bypass confirmations.
- Advance guidance from the actual application state. Respect cancellations, errors and alternate ways to complete a step. Never lock the workbench to enforce a lesson sequence.
- Verify that users can dismiss the coach at any step, continue in the same project without losing work, and repeat the task on their own data with the coach off.

## Code Quality Rules
- Prefer typed interfaces and clear domain models
- Every major module must include tests
- All new features must update docs
- Avoid hidden magic behavior; users must be able to inspect what rules were applied
- Long-running tasks must not block UI

## Engine and packaging checks
- Workspace suites in task cards and local guides are [integration checks](docs/architecture/parallel.md#集成和交接) unless explicitly required earlier. For each integrated Rust workspace revision run `cargo xtask lint` and `cargo xtask test-desktop`. Add `cargo xtask test-workflows` for project, I/O, migration, plugin or workflow changes. Preserve task-specific acceptance criteria, including performance targets. Reuse passing evidence only for the same revision, configuration and inputs.
- For changes confined to contributor guidance, check the diff, links, examples and affected documentation tools. Embedded manuals, bundled data and executable changes still require their applicable checks.
- After changing bundled data or first-run logic run `cargo run --locked -p textflow-dist -- resources`, workflow tests in a fresh workspace, and package verification. Keep personal data out of the repository and release. Keep weights out of Git. Bundle only the reviewed, hash-verified files with their notices.
- Include `cargo xtask test-tools` at integration for developer tool changes. Pin `gpui-liquid-glass` and its D3D11 renderer to the same upstream Git commit. On upgrades run `cargo test --locked -p gpui-liquid-glass --lib` and repeat the relevant GPUI replay.
- Windows releases default to the Studio portable ZIP and SHA256SUMS. Run `cargo xtask build` followed by `cargo xtask test-package`. Only add `--installer` or `--standalone-compute` when the user explicitly requests that specific package for the current build. A general build or release request does not opt into either. Keep the Compute and inference binaries inside Studio and verify inference with an empty user model library in each requested package.
- Use the pinned Rust toolchain. Keep macOS portability in mind when selecting dependencies.

## UX Rules
- Support medium and small desktop window sizes
- Use empty states and guided defaults
- Expose presets/templates where possible
- Make audit trails visible in the UI
- Prefer the pinned gpui-liquid-glass controls, typography, focus, overlay and scrolling behavior. Check the component library before building a control locally.
- New projects start with no documents, rules, nodes or runs. Keep presets opt-in.

## Native Desktop Validation
- Select replays by the affected interaction. A successful default `cargo xtask smoke` includes the workflow suite for that configuration. Focused replays such as `--files-only` omit it. Count equivalent coverage once.
- The native UI is not a Vite page. Use `cargo xtask smoke` for the GPUI interaction replay and inspect the generated frames at desktop and compact sizes. For packaged resources see `cargo xtask smoke --application-root <app> --release-capture`.
- Use isolated workspaces for smoke tests. Packaging and verification commands are in `docs/development.md`.
- For popup or positioning changes run `cargo xtask smoke --pickers-only` and inspect transition frames. Exercise long lists at fractional desktop scaling.
- For modal overlays and file drop zones run `cargo xtask smoke --modals-only`. Check `modal-layout.csv` and the foreground and background tooltip frames in both window sizes.
- For the first launch run `cargo xtask smoke --opening-only` in a new workspace. Check both window sizes, keyboard traversal, skip, replay and cancellation. Verify that the pointer stops at the actual New Project button without opening the form. Check the two full-text views and the export, then repeat with a different file in a new project with the coach closed. Exercise the alternate and recovery paths with `--introduction-only`. See [native validation](docs/development.md) for motion, scale and file-format checks.
- For guided practice run `cargo xtask smoke` separately with `--coach-only`, `--coach-tools-only`, `--coach-paths-only` and `--coach-search-only`. Use `--application-root <app> --release-capture --coach-labs-only` for workshops requiring packaged models and the sample plugin. Check both window sizes, saved progress, project isolation, and actual exported content.

## CI/CD Diagnosis Rules
- Future agents can check GitHub Actions workflow status and logs directly from the terminal if the local system has an authenticated GitHub CLI (`gh`).
- Use `gh run list --limit <N>` to view recent workflow run statuses.
- Use `gh run view <run-id>` to check run details and jobs.
- Use `gh run view --log --job=<job-id>` to fetch and debug failing step logs.

## Deliverables
- Working native desktop app and independent Rust compute engine
- Three reproducible teaching projects with source-attributed real records
- Documentation
- Packaging scripts
- Automated tests for core logic
