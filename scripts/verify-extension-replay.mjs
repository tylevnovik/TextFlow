// bun scripts/verify-extension-replay.mjs <replay> [--dist <release>]... [--report <new.json>] [--scratch <dir>]
// Compare a completed private GPUI smoke replay with trusted release archives.
// Only the verified Compute binaries and bundled example module are executed.
import { Database } from "bun:sqlite";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { parseArgs, isDeepStrictEqual } from "node:util";
import { gunzipSync } from "node:zlib";
import { canonical, check, csvRows, digest, fileDigest, load, parseJSON, root, run, sameSet, saveReport, utf8, withScratch } from "./verify/acceptance.mjs";
import { readZip } from "./verify/archive.mjs";

const usage = "bun scripts/verify-extension-replay.mjs <replay> [--dist <release>]... [--report <new.json>] [--scratch <dir>]";

export function checkArchives(dist) {
  const {product: {version}} = load(path.join(root, "textflow.config.json"));
  const studio = `TextFlow-Studio-${version}-windows-x64`;
  const compute = `TextFlow-Compute-${version}-windows-x64.zip`;
  const portable = studio + "-portable.zip";
  const allowed = [portable, studio + "-setup.exe", compute];
  const actual = fs.readdirSync(dist, {withFileTypes: true}).filter(d => !d.isDirectory() && /\.(zip|exe)$/i.test(d.name));
  check(actual.every(d => d.isFile() && allowed.includes(d.name)), "unexpected release artifact");
  const lines = utf8(fs.readFileSync(path.join(dist, "SHA256SUMS"))).replace(/\r?\n$/, "").split(/\r?\n/);
  const files = new Map();
  for (const line of lines) {
    const match = /^([a-f0-9]{64})  (.+)$/.exec(line);
    check(match && allowed.includes(match[2]) && !files.has(match[2]), "invalid or duplicate SHA256SUMS entry");
    files.set(match[2], match[1]);
  }
  check(files.has(portable), "missing portable Studio checksum");
  for (const [name, hash] of files) {
    check(actual.some(d => d.name === name), "missing release artifact: " + name);
    check(fileDigest(path.join(dist, name)) === hash, "SHA-256 mismatch: " + name);
  }
  const archive = files.has(compute) ? compute : portable;
  return {archive, sha256: files.get(archive)};
}

function projectFile(project, ...parts) {
  const resolved = fs.realpathSync.native(path.resolve(project, ...parts));
  const relative = path.relative(fs.realpathSync.native(project), resolved);
  check(relative && !relative.startsWith("..") && !path.isAbsolute(relative), "path outside replay project");
  return resolved;
}

export function readFixture(replay, home) {
  const frames = path.join(replay, "frames");
  check(utf8(fs.readFileSync(path.join(frames, "verified.txt"))).trim() === "GPUI replay complete", "incomplete GPUI replay");
  const projects = path.join(replay, "workspace", "projects");
  const found = fs.readdirSync(projects).filter(n => /迁移.*\.tfproj$/.test(n));
  check(found.length === 1, "expected one migrated replay fixture");
  const project = projectFile(projects, found[0]);
  const manifest = load(projectFile(project, "project.json"));
  const migration = load(projectFile(project, "migration.json"));
  check(migration.source_id === "old" && migration.documents === 3, "wrong migration source or document count");
  check(manifest.settings.dictionary_baseline === "project", "did not preserve original dictionary");
  const original = fs.readFileSync(projectFile(project, migration.original_manifest));
  check(original.equals(fs.readFileSync(path.join(frames, "archive.tfproj", "project.json"))), "original manifest changed");

  // SQLite may want to create shared memory next to a WAL-mode database.
  // Give it a private snapshot even though all SQL is read-only.
  const copy = path.join(home, "project.db");
  fs.copyFileSync(projectFile(project, "project.db"), copy);
  if (fs.existsSync(path.join(project, "project.db-wal"))) fs.copyFileSync(projectFile(project, "project.db-wal"), copy + "-wal");
  const db = new Database(copy, {readonly: true});
  let tables;
  try {
    check(db.query("SELECT COUNT(*) AS n FROM dictionary_tables WHERE built_in=1").get().n === 0, "unexpected built-in dictionaries");
    const entries = db.query("SELECT source FROM dictionary_entries").all();
    check(entries.length === 1 && entries[0].source === "因此", "incorrect migrated dictionary");
    tables = Object.fromEntries(db.query("SELECT result_key,payload_json_gz FROM result_tables").all()
      .map(row => [row.result_key, parseJSON(gunzipSync(row.payload_json_gz))]));
  } finally {
    db.close(true);
  }
  delete tables.report_files;
  for (const key of ["keyword_result", "wasm_table", "frequency_table"]) check(tables[key]?.length, "missing " + key);
  const history = manifest.run_history.at(-1);
  const directory = projectFile(project, "runs", history.run_id);
  const request = projectFile(directory, "request.json.gz");
  const {options} = parseJSON(gunzipSync(fs.readFileSync(request)));
  // v0.3.0 replays saved YAKE. The new replay opens the actual long picker,
  // chooses NC-Value by keyboard, and checks its audit after reloading.
  const keywordMethod = fs.existsSync(path.join(frames, "keyword-choice.png")) ? "nc_value" : "yake";
  check(options.keyword_method === keywordMethod, "wrong keyword method in saved request");
  if (keywordMethod === "nc_value") {
    const details = history.execution_plan.operations?.keyword_extraction?.details;
    check(details?.keyword_method === keywordMethod && details.project_scoring === "corpus",
      "wrong NC-Value audit in saved execution plan");
  }
  const moduleId = options.table_steps[0].action.config.sha256;
  const records = csvRows(fs.readFileSync(projectFile(directory, "outputs", "wasm_table.csv")));
  const rows = records.map(row => {
    check(/^\d+$/.test(row.tf) && row.share_percent?.trim() && Number.isFinite(Number(row.share_percent)), "invalid plugin CSV");
    return {term: row.term, tf: Number(row.tf), share_percent: Number(row.share_percent)};
  });
  check(isDeepStrictEqual(rows, tables.wasm_table), "plugin CSV differs from saved plugin table");
  return {request, inputId: history.execution_plan.input_sha256, moduleId, tables, keywordMethod};
}

export function verify(replay, distributions, scratch) {
  return withScratch(scratch, "tf-replay-", home => {
    const {request, inputId, moduleId, tables, keywordMethod} = readFixture(replay, home);
    const hash = digest(canonical(tables)), checks = [];
    for (const dist of distributions) {
      const {archive, sha256} = checkArchives(dist);
      const bytes = fs.readFileSync(path.join(dist, archive));
      check(digest(bytes) === sha256, "release archive changed during verification");
      const folder = fs.mkdtempSync(path.join(home, "compute-"));
      readZip(bytes, (name, data) => {
        // No archive-provided path is used for extraction outside this allowlist.
        if (["textflow-compute.exe", "textflow-infer.exe", "term-share.wasm"].includes(name)) {
          fs.writeFileSync(path.join(folder, name), data, {flag: "wx", mode: 0o700});
        }
      });
      const plugin = path.join(folder, "term-share.wasm"), exe = path.join(folder, "textflow-compute.exe");
      check(fileDigest(plugin) === moduleId, "wrong plugin version");
      const args = ["--input", request];
      const rejected = run(folder, exe, args, {fail: true, timeout: 180_000});
      check(rejected.includes(moduleId), "missing-plugin error did not identify the required module");
      for (const threads of [1, 6]) {
        const stdout = run(folder, exe, [...args, "--threads", String(threads), "--plugin", plugin], {timeout: 180_000});
        const {input_sha256, tables: output} = parseJSON(stdout);
        check(input_sha256 === inputId, "input digest differs from Studio");
        const keys = Object.keys(tables);
        check(sameSet(keys, Object.keys(output)), "different table keys");
        for (const key of keys) check(isDeepStrictEqual(output[key], tables[key]), `different values in ${key} with ${threads} thread(s)`);
        check(digest(canonical(output)) === hash, "table fingerprint mismatch");
        checks.push({package: path.basename(dist), archive_sha256: sha256, threads, input_sha256,
          compared: keys.length, rows: Object.values(output).reduce((sum, rows) => sum + rows.length, 0), tables_sha256: hash});
        console.log(`${path.basename(dist)} · ${threads} thread(s) · ${keys.length} tables verified`);
      }
    }
    return {
      documents: 3, preserves_manifest: true, uses_saved_dictionary: true, enabled_only: true, keyword_method: keywordMethod,
      keyword_rows: tables.keyword_result.length, module_sha256: moduleId, plugin_csv_rows: tables.wasm_table.length,
      tables: Object.keys(tables).sort(), checks
    };
  });
}

function main() {
  const {values, positionals} = parseArgs({
    allowPositionals: true, options: {
      dist: {type: "string", multiple: true}, report: {type: "string"}, scratch: {type: "string"},
      help: {type: "boolean", short: "h"}
    }
  });
  if (values.help) return console.log(usage);
  check(positionals.length === 1, usage);
  check(!values.report || !fs.existsSync(values.report), "choose a new report path");
  const dist = values.dist ?? [path.join(root, "dist", "native")];
  const report = verify(path.resolve(positionals[0]), dist.map(d => path.resolve(d)), path.resolve(values.scratch ?? os.tmpdir()));
  if (values.report) saveReport(path.resolve(values.report), report);
}

if (import.meta.main) {
  try { main(); } catch (error) { console.error(error.message); process.exitCode = 1; }
}
