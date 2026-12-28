import { test, expect } from "bun:test";
import { Database } from "bun:sqlite";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { gzipSync } from "node:zlib";
import { digest, fileDigest, load, root, withScratch } from "../verify/acceptance.mjs";
import { checkArchives, readFixture } from "../verify-extension-replay.mjs";

test("portable Studio supplies Compute unless the manifest selects the standalone archive", () => {
  withScratch(os.tmpdir(), "tf-dist-", dist => {
    const version = load(path.join(root, "textflow.config.json")).product.version;
    const studio = `TextFlow-Studio-${version}-windows-x64`;
    const compute = `TextFlow-Compute-${version}-windows-x64.zip`;
    const portable = studio + "-portable.zip";
    const names = [compute, studio + "-setup.exe", portable];
    const manifest = path.join(dist, "SHA256SUMS");
    const lines = names.map(name => digest(name) + "  " + name + "\r\n");
    const write = text => fs.writeFileSync(manifest, text);
    const check = () => checkArchives(dist);
    fs.writeFileSync(path.join(dist, portable), portable);
    write(lines[2]);
    expect(check()).toEqual({archive: portable, sha256: digest(portable)});
    write(lines.join(""));
    expect(check).toThrow("missing");
    for (const name of names.slice(0, 2)) fs.writeFileSync(path.join(dist, name), name);
    write(lines[0] + lines[2]);
    expect(check()).toEqual({archive: compute, sha256: digest(compute)});
    write(lines[1] + lines[2]);
    expect(check()).toEqual({archive: portable, sha256: digest(portable)});
    write(lines.join(""));
    expect(check()).toEqual({archive: compute, sha256: digest(compute)});
    write(lines.slice(0, 2).join(""));
    expect(check).toThrow("missing");
    write(lines.join("") + lines[0]);
    expect(check).toThrow("duplicate");
    write(lines.join(""));
    fs.writeFileSync(path.join(dist, compute), "changed");
    expect(check).toThrow("SHA-256");
    write(lines[2]);
    expect(check()).toEqual({archive: portable, sha256: digest(portable)});
    fs.writeFileSync(path.join(dist, "other.zip"), "unverified");
    expect(check).toThrow("unexpected");
  });
});

function fixture(replay) {
  function put(relative, value) {
    const file = path.join(replay, relative);
    fs.mkdirSync(path.dirname(file), {recursive: true});
    if (typeof value === "object") value = JSON.stringify(value);
    fs.writeFileSync(file, file.endsWith(".gz") ? gzipSync(value) : value);
  }
  const project = "workspace/projects/迁移副本.tfproj/";
  put("frames/verified.txt", "GPUI replay complete\n");
  put("frames/archive.tfproj/project.json", {id: "old"});
  put(project + "source.json", {id: "old"});
  put(project + "migration.json", {source_id: "old", documents: 3, original_manifest: "source.json"});
  put(project + "project.json", {
    settings: {dictionary_baseline: "project"}, run_history: [{run_id: "r", execution_plan: {input_sha256: "input"}}]
  });
  put(project + "runs/r/request.json.gz", {
    options: {keyword_method: "yake", table_steps: [{action: {config: {sha256: "plugin"}}}]}
  });
  put(project + "runs/r/outputs/wasm_table.csv", 'term,tf,share_percent\n"甲,乙",2,25.0\n');
  const file = path.join(replay, project, "project.db");
  const db = new Database(file, {create: true});
  try {
    db.exec(`CREATE TABLE dictionary_tables(built_in INTEGER);
      CREATE TABLE dictionary_entries(source TEXT);
      INSERT INTO dictionary_entries VALUES ('因此');
      CREATE TABLE result_tables(result_key TEXT, payload_json_gz BLOB);`);
    const stmt = db.query("INSERT INTO result_tables VALUES (?,?)");
    for (const key of ["wasm_table", "keyword_result", "frequency_table", "report_files"]) {
      stmt.run(key, gzipSync('[{"term":"甲,乙","tf":2,"share_percent":25.0}]'));
    }
  } finally {
    db.close(true);
  }
  return {file, put, project};
}

test("read-only replay snapshots check the source, native dictionary and plugin CSV", () => {
  withScratch(os.tmpdir(), "tf-fixture-", replay => {
    const {file, put, project} = fixture(replay);
    const before = fileDigest(file);
    const read = () => withScratch(replay, "snapshot-", home => readFixture(replay, home));
    const result = read();
    expect(Object.keys(result.tables).sort()).toEqual(["frequency_table", "keyword_result", "wasm_table"]);
    expect(result.moduleId).toBe("plugin");
    expect(result.inputId).toBe("input");
    expect(result.keywordMethod).toBe("yake");
    put(project + "runs/r/outputs/wasm_table.csv", "term,tf,share_percent\n甲,2,30\n");
    expect(read).toThrow("plugin CSV");
    put(project + "source.json", {id: "changed"});
    expect(read).toThrow("manifest changed");
    put(project + "migration.json", {source_id: "old", documents: 3, original_manifest: "../../../frames/archive.tfproj/project.json"});
    expect(read).toThrow("outside replay project");
    expect(fileDigest(file)).toBe(before);
  });
});

test("long picker replay requires matching NC-Value request and corpus audit", () => {
  withScratch(os.tmpdir(), "tf-fixture-", replay => {
    const {put, project} = fixture(replay);
    const read = () => withScratch(replay, "snapshot-", home => readFixture(replay, home));
    put("frames/keyword-choice.png", "marker");
    expect(read).toThrow("keyword method");
    put(project + "runs/r/request.json.gz", {
      options: {keyword_method:"nc_value", table_steps:[{action:{config:{sha256:"plugin"}}}]}
    });
    expect(read).toThrow("NC-Value audit");
    const plan = {input_sha256:"input", operations:{keyword_extraction:{
      details:{keyword_method:"nc_value", project_scoring:"corpus"}
    }}};
    put(project + "project.json", {
      settings:{dictionary_baseline:"project"}, run_history:[{run_id:"r", execution_plan:plan}]
    });
    expect(read().keywordMethod).toBe("nc_value");
  });
});
