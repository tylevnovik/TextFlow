import fs from "node:fs";
import path from "node:path";
import { check, csvRows, parseJSON, run, utf8 } from "./acceptance.mjs";
import { readZip } from "./archive.mjs";

function sheetCounts(folder) {
  const file = path.join(folder, "tables.xlsx");
  readZip(fs.readFileSync(file), () => {});
  const powershell = process.platform === "win32"
    ? path.join(process.env.SystemRoot, "System32", "WindowsPowerShell", "v1.0", "powershell.exe")
    : "pwsh";
  const code = fs.readFileSync(path.join(import.meta.dir, "workbook.ps1"), "utf8");
  // The script itself is fixed. No user-supplied path becomes shell source.
  return parseJSON(run(folder, powershell, ["-NoProfile", "-NonInteractive", "-Command", code], {
    env: {TEXTFLOW_CHECK_WORKBOOK: file}, timeout: 120_000
  }));
}

export function validateExports(folder, tables, model) {
  let count = 0;
  for (const [name, rows] of Object.entries(tables)) {
    if (!rows.length) continue;
    check(/^(semantic|research)_[a-z0-9_]+$/.test(name), "invalid table name");
    const records = csvRows(fs.readFileSync(path.join(folder, name + ".csv")));
    check(records.length === rows.length, name + " CSV count");
    rows.forEach((row, index) => {
      for (const key of ["doc_id", "unit_id", "source_doc_id", "target_doc_id", "vector"]) {
        if (Object.hasOwn(row, key)) check(records[index][key] === String(row[key]), name + " CSV/JSON mismatch in " + key);
      }
    });
    count++;
  }
  const counts = sheetCounts(folder);
  const sheets = Object.keys(counts).length;
  check(sheets >= count, "missing spreadsheets");
  for (const [key, title] of Object.entries({embedding: "文本向量", ner: "命名实体识别", projection: "语义地图", rerank: "相关性重排"})) {
    check(counts[title] === tables["semantic_" + key].length, title + " XLSX/JSON count");
  }
  const html = utf8(fs.readFileSync(path.join(folder, "report.html"))).toLowerCase();
  for (const label of ["<html", "语义地图", "命名实体识别", model, "bm25", "hnsw", "因果", "近邻"]) {
    check(html.includes(label), "HTML missing recorded method or caveat: " + label);
  }
  const graphics = fs.readdirSync(folder).filter(name => name.endsWith(".png"));
  check(graphics.length, "missing PNG charts");
  for (const name of graphics) {
    const data = fs.readFileSync(path.join(folder, name));
    check(data.subarray(0, 8).toString("hex") === "89504e470d0a1a0a" &&
      data.subarray(-8).toString("hex") === "49454e44ae426082", "invalid PNG");
  }
  return {semantic_csv: count, sheets, png: graphics.length, html: true, json: true};
}
