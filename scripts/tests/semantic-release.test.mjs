import { test, expect } from "bun:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { crc32 } from "node:zlib";
import { canonical, csvRows, parseJSON, saveReport, withScratch } from "../verify/acceptance.mjs";
import { readZip } from "../verify/archive.mjs";
import { cosine, verifyEmbeddings } from "../verify/semantic-runner.mjs";
import { checkEntityOffsets } from "../verify-semantic-release.mjs";

test("audit fingerprints preserve numeric notation and sorted nested keys", () => {
  const restored = parseJSON(Buffer.from('{"z":[0.0,-0.0,1.000e-5,1e3,1e16],"a":{"分":1,"a":2}}'));
  expect(canonical(restored)).toBe('{"a":{"a":2,"分":1},"z":[0.0,-0.0,1e-05,1000.0,1e+16]}');
  expect(() => parseJSON("[1e1000]")).toThrow("non-finite");
  expect(() => parseJSON("[9007199254740993]")).toThrow("lossless");
});

test("CSV handles BOM, multiline quoted fields and escaped quotes, rejects broken records", () => {
  const csv = text => csvRows(Buffer.from(text));
  expect(csv('\ufeffterm,vector,other\r\n"一\r\n""二""","[1,2]",\r\n')).toEqual([
    {term: '一\r\n"二"', vector: "[1,2]", other: ""}
  ]);
  for (const bad of ['a,a\n1,2', 'a,b\n"oops,2', 'a,b\n1', 'a\n"x"y', 'a\n1,2']) {
    expect(() => csv(bad)).toThrow();
  }
});

test("private scratch is removed on validation failure and reports never overwrite", () => {
  withScratch(os.tmpdir(), "tf-root-", root => {
    const target = path.join(root, "report.json");
    saveReport(target, {rows: 42});
    expect(() => saveReport(target, {})).toThrow();
    expect(() => withScratch(root, "verify-", home => {
      fs.writeFileSync(path.join(home, "temporary"), "delete only this");
      throw new Error("expected failure");
    })).toThrow("expected failure");
    expect(fs.readdirSync(root)).toEqual(["report.json"]);
    expect(JSON.parse(fs.readFileSync(target, "utf8"))).toEqual({rows: 42});
  });
});

test("NER offsets are byte ranges even after a non-BMP character", () => {
  const docs = [{doc_id: "d", raw_text: "🚆 李明"}];
  const entity = {doc_id: "d", entity: "李明", start_byte: 5, end_byte: 11, score: 0.9};
  checkEntityOffsets([entity], docs);
  for (const invalid of [{start_byte: 3}, {end_byte: 15}, {score: 1.1}, {doc_id: "missing"}]) {
    expect(() => checkEntityOffsets([{...entity, ...invalid}], docs)).toThrow();
  }
});

test("cross-backend cosine handles rounding and rejects incompatible or degenerate vectors", () => {
  expect(cosine([1.0000002, 0], [1.0000003, 0])).toBe(1);
  expect(cosine([0, 1], [0, -3])).toBe(-1);
  expect(cosine([0, 1], [1, 0])).toBe(0);
  expect(() => cosine([0, 0], [1, 0])).toThrow("zero vector");
  expect(() => cosine([0, 1], [1, NaN])).toThrow("non-finite");
  expect(() => cosine([0, Infinity], [1, 0])).toThrow("non-finite");
  expect(() => cosine([0, 1], [1])).toThrow("dimensions");
});

test("embeddings permit multiple units per document and enforce model dimensions and length", () => {
  const row = {doc_id: "a", vector: "[0.6,0.8]", dimensions: 2, model: "x"};
  const run = records => verifyEmbeddings(records, "x", 2, [{doc_id: "a"}]);
  run([row, row]);
  for (const drift of [{doc_id: "b"}, {model: "z"}, {vector: "[1,1]"}, {vector: "[1,null]"}, {dimensions: 3}]) {
    expect(() => run([{...row, ...drift}])).toThrow();
  }
});

function zip(name, payload) {
  const bytes = Buffer.from(payload), filename = Buffer.from(name), crc = crc32(bytes);
  const local = Buffer.alloc(30), record = Buffer.alloc(46), end = Buffer.alloc(22);
  local.writeUInt32LE(0x04034b50, 0);
  record.writeUInt32LE(0x02014b50, 0);
  for (const [buf, at] of [[local, 14], [record, 16]]) {
    buf.writeUInt32LE(crc, at);
    buf.writeUInt32LE(bytes.length, at + 4);
    buf.writeUInt32LE(bytes.length, at + 8);
    buf.writeUInt16LE(filename.length, at + 12);
  }
  end.writeUInt32LE(0x06054b50);
  end.writeUInt16LE(1, 8);
  end.writeUInt16LE(1, 10);
  end.writeUInt32LE(record.length + filename.length, 12);
  end.writeUInt32LE(local.length + filename.length + bytes.length, 16);
  return Buffer.concat([local, filename, bytes, record, filename, end]);
}

test("ZIP checks entry names, sizes, header consistency and CRC before handing out executable bytes", () => {
  const archive = zip("a", "payload"), rows = [];
  readZip(archive, (name, data) => rows.push([name, data.toString()]));
  expect(rows).toEqual([["a", "payload"]]);
  for (const name of ["../escape", "/outside", "c:ads", "folder\\bad.exe"]) {
    expect(() => readZip(zip(name, "test"), () => {})).toThrow("unsafe ZIP");
  }
  const changed = Buffer.from(archive);
  changed[30] ^= 1;
  expect(() => readZip(changed, () => {})).toThrow("header mismatch");
  archive[31] ^= 1;
  expect(() => readZip(archive, () => {})).toThrow("CRC");
  expect(() => readZip(archive.subarray(0, -3), () => {})).toThrow();
});
