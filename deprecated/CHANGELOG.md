# Changelog

## Unreleased

- Add 14 native semantic workflow nodes, nine guided presets, a local model library, and a standalone Rust inference worker. Download or import only the models you use.
- Generate local embeddings, combine vector and BM25 search with optional reranking, and inspect duplicate candidates, clusters, topics, keywords, document maps and nine research tables.
- Add Chinese sentiment and entities, multilingual zero-shot classification and stance, auditable model versions and batch-aware vector reuse. RTen runs by default. Windows x64 can use an optional ORT and DirectML package.
- Validate release packages with real model runs and include a synthetic semantic example. Bound each vector cache and clean up per-test Python workspaces on completion.

- Run YAKE, TF-IDF or automatic keyword selection in Studio and Compute. Native regex rules support common Python lookarounds, backreferences and replacement groups.
- Migrate legacy JSON and SQLite projects into separate native copies with source manifests, recoverable artifacts and migration reports.
- Install local WebAssembly table nodes with a content check and explicit confirmation. The independent Rust SDK, term-share example and Compute worker use the same v1 interface.

- TextFlow Studio now starts in a native Rust desktop built with GPUI Liquid Glass. It covers projects, mapped imports, dictionary audits, workflow editing, searchable results, concordances, reviews, experiments and run history. F1 opens a searchable, context-sensitive offline manual with copyable command examples. Ctrl+P finds objects and commands. Ctrl+K checks a workflow and previews its input.
- The standard Windows installer and portable distribution run without Python, Node or a WebView. The optional compatibility package includes the existing Python engine. The [migration guide](docs/current-status.md) lists algorithm and graph differences. Back up important projects before switching.
- Added a standalone [TextFlow Compute](docs/compute.md) command and a reusable Rust library. Saved runs include the analysis request, input and execution plan. The compiler checks graph dependencies, identifies shared inputs and fuses compatible statistics. CPU workers, incremental preprocessing, bounded result reuse and streamed exports support large projects.
- Ctrl+D duplicates an analysis or a preprocessing step with its downstream analyses. Compare tokenization and filtering in one run, inspect rule hits by path and trace results to the corresponding saved tokens. Equivalent paths share work before filtering within a bounded memory budget.
- Compare full count tables within a run by term, document, year or unordered pair. Export the filtered differences, review either source, and inspect or export individual co-occurrence windows with verified counts.
- Identical incremental runs can reuse the last verified analysis in the same session. Each run has its own files, artifacts, log and a link to the original computation. Full runs always recompute.
- Reuse the compiled dictionary when editing individual documents in a session. Limit the size of long phrase prefixes in the candidate index and check each match against the complete phrase.
- Added an optional `RuleSession` API and explicit `--stdio` dictionary binding. Repeated requests can transmit just the dictionary digest and new documents. Regular queries remain independent.
- Stream and validate saved requests in Compute. Large rectangular result tables now decode in batches for full-table browsing and historical exports. Re-exporting CSV and Excel can use the same column dictionaries concurrently.
- Stop native project copies, backups, restores and result exports before final publication. Existing project files and previously saved exports remain intact.
- Follow a node's upstream and downstream paths with F, use short labels at overview zoom, navigate with Page Up and Page Down, and press L for an undoable layout of the draft.
- Stream CSV and JSONL files in batches. Column projection can run in parallel with ordered SQLite writes while preserving duplicate handling and issue order. Stop native previews or roll back a batch before commit and retry using the confirmed preview.
- Inspect and override encoding, CSV delimiter, Excel sheet and header per file in Studio. Confirmed imports verify the source digest and record the settings used. History lookup uses an index to avoid repeated scans of compressed data.
- Open the first workflow check from the project overview. Select an exact source or institution from the summary, or review missing metadata without changing the corpus.
- Added generated teaching data, native interaction tests, package installation checks and [reproducible benchmarks](docs/benchmark.md). The previous Tauri workbench and its documentation remain available for comparison.

## v0.2.0 - 2026-05-26

### Highlights

- **Backend-Driven Node Schema Refactor**: Replaced frontend-coupled node configurations with schemas dynamically served by the Python backend catalog.
- **FastAPI Migration**: Ported the Python engine sidecar API from custom request dispatchers to a robust FastAPI application structure.
- **Fluent UI Workbench Integration**: Refactored the workflow workspace, adding dynamic node editing panels and slots using Fluent UI component guidelines.
- **Python Engine Restructuring**: Consolidated domain models, registry, and execution scheduler to improve modularity and clean architectural boundaries.
- **Performance & Testing**: Split engine tests into fast and full suites, and added contract validation tests for node schemas and catalog parity.

### Performance

- Split Python engine verification into a default `test:engine` fast tier and a heavier `test:engine:full` tier so day-to-day changes do not always pay for bundled sample integration coverage.
- Moved the three official revised-flow sample projects to a build-time bundled workspace template that ships inside the Python sidecar, avoiding first-run live generation for empty workspaces.

### Fixes

- Fixed IncoPat import presets to match real exported column names such as `标题 (中文)` / `摘要 (中文)` / `IPC`, added broader patent-text fallbacks, and improved source-field matching across punctuation and spacing variants.
- Fixed XLSX import normalization so empty spreadsheet cells no longer become literal `nan`, required-field checks correctly treat blank cells as missing, and date-like values now produce a usable document year.
- Fixed the advanced import field editor losing focus while typing by keeping mapping-row React keys stable during inline edits.

## v0.1.1 - 2026-04-25

### Highlights

- Promoted the current desktop build to `0.1.1` because `v0.1.0` already exists on GitHub and points to an older commit.
- Added nine backend-built official scenario sample projects based on public datasets, with strict English/Chinese `1:1` row balance.
- Switched the project model and runtime documentation to the current workflow-only native DAG execution path.
- Kept the result and export surfaces focused on lazy artifact previews, run diff, review queue and experiment matrix.

### Fixes

- Fixed project overview startup/rendering slowdown by removing full `run.logs` rendering from the overview page. The overview now shows only the latest three run summaries; full history stays in the results page.
- Fixed stale live workflow state leaking into the editor after a run completes.
- Fixed run artifact rendering for real artifact handles instead of assuming legacy step summaries.
- Reduced repeated large project refresh/write paths in the desktop store and Python project store.
- Replaced stale demo-style sample data with backend-generated public-source sample caches.

### Validation

- `npm run test --workspace apps/desktop`
- `npm run lint`
- `npm run test:engine`
- `npm run tauri:build --workspace apps/desktop`

### Release Asset

- `TextFlow Studio_0.1.1_x64-setup.exe`
