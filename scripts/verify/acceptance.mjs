// Shared by the two local release checks. Never pass inherited TextFlow settings
// or the invoking user's application directories to an executable under test.
import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";

export const root = path.resolve(import.meta.dir, "../..");
export function check(value, message) {
  if (!value) throw new Error(message);
}

export function sameSet(a, b) {
  const left = new Set(a), right = new Set(b);
  return left.size === right.size && [...left].every(k => right.has(k));
}

export function digest(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

export function fileDigest(file) {
  const fd = fs.openSync(file, "r");
  try {
    const sha = createHash("sha256"), buf = Buffer.allocUnsafe(1024 * 1024);
    for (;;) {
      const count = fs.readSync(fd, buf);
      if (!count) return sha.digest("hex");
      sha.update(buf.subarray(0, count));
    }
  } finally {
    fs.closeSync(fd);
  }
}

const decoder = new TextDecoder("utf-8", { fatal: true });
export const utf8 = bytes => decoder.decode(bytes);
const decimalKeys = new WeakMap();

// Existing audit fingerprints distinguish JSON 1.0 from 1. Preserve these
// annotations on the source rows instead of mutating the data under test.
export function parseJSON(bytes) {
  return JSON.parse(typeof bytes === "string" ? bytes : utf8(bytes), function (key, value, ctx) {
    if (typeof value === "number") {
      check(Number.isFinite(value), "non-finite JSON number");
      if (/[.eE]/.test(ctx.source)) {
        if (!decimalKeys.has(this)) decimalKeys.set(this, new Set());
        decimalKeys.get(this).add(key);
      } else {
        check(Number.isSafeInteger(value), "integer outside lossless range");
      }
    }
    return value;
  });
}
export const load = file => parseJSON(fs.readFileSync(file));

function decimal(value) {
  if (Object.is(value, -0)) return "-0.0";
  const magnitude = Math.abs(value);
  if (magnitude >= 1e16 || (magnitude > 0 && magnitude < 1e-4)) {
    return value.toExponential().replace(/e([+-])(\d)$/, "e$10$2");
  }
  return Number.isInteger(value) ? value + ".0" : String(value);
}

export function canonical(value) {
  if (value === null || typeof value !== "object") {
    check(value !== undefined && (typeof value !== "number" || Number.isFinite(value)), "invalid JSON value");
    return JSON.stringify(value);
  }
  const decimals = decimalKeys.get(value);
  const encode = key => decimals?.has(String(key)) ? decimal(value[key]) : canonical(value[key]);
  if (Array.isArray(value)) return "[" + value.map((_, i) => encode(i)).join(",") + "]";
  return "{" + Object.keys(value).sort().map(key => JSON.stringify(key) + ":" + encode(key)).join(",") + "}";
}

export function saveReport(file, report) {
  fs.mkdirSync(path.dirname(file), {recursive: true});
  fs.writeFileSync(file, JSON.stringify(report, null, 2) + "\n", {flag: "wx", mode: 0o600});
}

export function sameFile(a, b) {
  const real = name => fs.realpathSync.native(name);
  return process.platform === "win32" ? real(a).toLowerCase() === real(b).toLowerCase() : real(a) === real(b);
}

export function withScratch(parent, prefix, execute) {
  fs.mkdirSync(parent, { recursive: true });
  const root = fs.realpathSync.native(parent);
  const home = fs.mkdtempSync(path.join(root, prefix));
  try {
    return execute(home);
  } finally {
    // Remove only the private directory we created, never a parent or a link.
    check(path.dirname(home) === root && !fs.lstatSync(home).isSymbolicLink() &&
      sameFile(root, path.dirname(fs.realpathSync.native(home))), "unsafe scratch directory");
    fs.rmSync(home, {recursive: true, maxRetries: 4, retryDelay: 80});
  }
}

function isolatedEnvironment(home) {
  const env = {};
  for (const key of ["SystemRoot", "WINDIR", "COMSPEC", "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS", "LANG", "LC_ALL"]) {
    if (process.env[key]) env[key] = process.env[key];
  }
  env.PATH = process.platform === "win32" ? path.join(env.SystemRoot, "System32") + ";" + env.SystemRoot : "/usr/bin:/bin";
  for (const key of ["TEMP", "TMP", "TMPDIR", "LOCALAPPDATA", "APPDATA", "HOME", "USERPROFILE", "TEXTFLOW_WORKSPACE_ROOT"]) {
    env[key] = home;
  }
  return env;
}

export function run(home, executable, args, {env, input, fail, timeout = 600_000} = {}) {
  const proc = Bun.spawnSync({
    cmd: [executable, ...args], cwd: home, env: {...isolatedEnvironment(home), ...env},
    windowsHide: true, timeout, stdin: input === undefined ? "ignore" : Buffer.from(input), stdout: "pipe", stderr: "pipe"
  });
  const label = path.basename(executable) + " " + args[0];
  if (fail) {
    check(proc.exitCode > 0 && proc.exitCode < 256 && !proc.signalCode && proc.stderr.length > 0,
      label + " should return a diagnostic");
    return proc.stderr;
  }
  check(proc.success, `${label} exited with ${proc.exitCode}\n${proc.stderr.toString().slice(-1400)}`);
  return proc.stdout;
}

// CSV emitted by the native exporter may include quoted CRLFs, commas,
// escaped quotes, and a UTF-8 BOM. Missing columns must never compare equal.
export function csvRows(bytes) {
  const text = utf8(bytes), rows = [];
  let row = [], field = "", quoted = false, closed = false;
  for (let i = 0; i <= text.length; i++) {
    const c = text[i];
    if (quoted) {
      check(c !== undefined, "unterminated CSV quote");
      if (c !== '"') field += c;
      else if (text[i + 1] === '"') { field += '"'; i++; }
      else { quoted = false; closed = true; }
    } else if (c === "," || c === "\n" || c === "\r" || c === undefined) {
      if (c === "," || field || row.length || closed) {
        row.push(field);
        if (c !== ",") { rows.push(row); row = []; }
      }
      if (c === "\r" && text[i + 1] === "\n") i++;
      field = ""; closed = false;
    } else if (c === '"' && !field && !closed) quoted = true;
    else {
      check(c !== '"' && !closed, "malformed CSV field");
      field += c;
    }
  }
  const header = rows.shift();
  check(header?.length && new Set(header).size === header.length, "missing or duplicate CSV header");
  return rows.map(record => {
    check(record.length === header.length, "invalid CSV width");
    return Object.fromEntries(header.map((key, i) => [key, record[i]]));
  });
}
