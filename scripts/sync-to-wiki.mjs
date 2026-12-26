// bun scripts/sync-to-wiki.mjs [output] [--previous <previous checkout>] [--prune]
import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";
import { parseArgs } from "node:util";

const repoRoot = path.resolve(import.meta.dir, "..");
const defaultRepo = "tylevnovik/TextFlow";
const read = file => fs.readFileSync(file, "utf8").replace(/\r\n?/g, "\n");
const fold = name => name.normalize("NFC").toLowerCase();
const inside = (parent, file) => {
  const rel = path.relative(parent, file);
  return !path.isAbsolute(rel) && rel !== ".." && !rel.startsWith(".." + path.sep);
};

function sources(root) {
  const pages = new Map(), names = new Set(["_sidebar.md"]);
  function walk(relative) {
    const dir = path.join(root, relative);
    if (fs.lstatSync(dir).isSymbolicLink()) throw new Error("Linked docs directory: " + relative);
    for (const entry of fs.readdirSync(dir, {withFileTypes: true}).sort((a, b) => a.name.localeCompare(b.name, "en"))) {
      const file = relative + "/" + entry.name;
      if (entry.isSymbolicLink()) throw new Error("Linked docs entry: " + file);
      if (entry.isDirectory()) walk(file);
      if (!entry.isFile() || !/\.md$/i.test(file)) continue;
      const name = file === "docs/README.md" ? "Home.md" : file.slice(5, -3).replaceAll("/", "-") + ".md";
      if (names.has(fold(name)) || /[<>:"\\|?*\x00-\x1f]/.test(name)) throw new Error("Unsafe or conflicting wiki page: " + name);
      names.add(fold(name));
      pages.set(file, name);
    }
  }
  walk("docs");
  if (!pages.has("docs/README.md")) throw new Error("Missing docs/README.md");
  return pages;
}

const encodePath = value => value.split("/").map(part =>
  encodeURIComponent(part).replaceAll("(", "%28").replaceAll(")", "%29")
).join("/");

function destination(url, file, context) {
  if (/^(?:[a-z][a-z\d+.-]*:|\/\/|[?#]|$)/i.test(url)) return url;
  const [raw, suffix] = url.split(/(?=[?#])(.+)$/s);
  let relative;
  try { relative = decodeURIComponent(raw.replace(/\\([()])/g, "$1")); }
  catch { return url; }
  const {root, pages, repository, warnings} = context;
  const key = path.posix.normalize(relative.startsWith("/") ? relative.slice(1) :
    path.posix.join(path.posix.dirname(file), relative)).replace(/\/$/, "");
  const target = path.resolve(root, key);
  if (!inside(root, target) || /[\\\0]/.test(key)) return url;
  const page = pages.get(key) ?? pages.get(key + "/README.md");
  if (page) return encodePath(page.slice(0, -3)) + (suffix ?? "");
  if (!fs.existsSync(target) || !inside(root, fs.realpathSync.native(target))) {
    warnings.add(file + " → " + url);
    return url;
  }
  const directory = fs.statSync(target).isDirectory();
  const image = !directory && /\.(png|jpe?g|gif|webp|avif|svg|bmp|ico)$/i.test(key);
  const base = image ? `https://raw.githubusercontent.com/${repository}/main` :
    `https://github.com/${repository}/${directory ? "tree" : "blob"}/main`;
  return base + (key === "." ? "" : "/" + encodePath(key)) + (suffix ?? "");
}

// Rewrite only destinations, leaving link labels, optional titles, queries,
// anchors, code examples and the Markdown around an image unchanged.
function markdown(text, link) {
  let fence;
  return text.split("\n").map(line => {
    const opening = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(line);
    if (fence) {
      if (opening && opening[1].startsWith(fence) && !opening[2].trim()) fence = null;
      return line;
    }
    if (opening) { fence = opening[1]; return line; }
    if (/^(?: {4}|\t)/.test(line)) return line;
    const target = (match, prefix, url) => prefix + (url.startsWith("<") ? "<" + link(url.slice(1, -1)) + ">" : link(url));
    return line.replace(/(`+).*?\1|[^`]+/g, (chunk, ticks) => ticks ? chunk : chunk
      .replace(/(\]\(\s*|^ {0,3}\[[^\]]+\]:\s+)(<[^>\n]+>|(?:\\.|[^\s()<>\\]|\([^()\n]*\))+)/g, target)
      .replace(/(<(?:img|a)\b[^>]*?\b(?:src|href)\s*=\s*)(["'])(.*?)\2/gi,
        (_, prefix, quote, url) => prefix + quote + link(url) + quote));
  }).join("\n");
}

// A wiki may still have the prior converter's unmarked output. Compare that
// content byte for byte (after newline normalization) before claiming a page.
function previousBody(text, file, {root, pages}) {
  return text.replace(/\[([^\]]+)\]\(([^)]+)\)/g, (whole, label, url) => {
    const [target, fragment] = url.split(/#(.+)$/);
    if (!target.endsWith(".md") || /^(https?:\/\/|mailto:|#)/.test(url)) return whole;
    const key = path.posix.join(path.posix.dirname(file), target);
    const page = pages.get(key);
    if (!page && (!inside(root, path.resolve(root, key)) || !fs.existsSync(path.join(root, key)))) return whole;
    const href = page ? page.slice(0, -3) : `https://github.com/${defaultRepo}/blob/main/${key}`;
    return `[${label}](${href}${fragment ? "#" + fragment : ""})`;
  });
}

// The index uses "- [title](page) · explanation" for each guide. Keep the
// explanations and introductory paragraphs on Home, out of the narrow sidebar.
function sidebar(home) {
  const rows = [];
  for (const line of home.split("\n")) {
    if (/^## .+/.test(line)) rows.push("", line, "");
    const item = /^(- \[[^\]]+\]\(\S+?\)) · .+/.exec(line);
    if (item) rows.push(item[1]);
  }
  if (!rows.some(line => line.startsWith("- "))) return home;
  return ["**[TextFlow Studio](Home)**", ...rows, ""].join("\n");
}

function render(root, repository, warnings, legacy = false) {
  const pages = sources(root);
  const context = {root, pages, repository, warnings};
  const result = new Map();
  for (const [file, name] of pages) {
    const body = read(path.join(root, file));
    const value = legacy ? previousBody(body, file, context) : markdown(body, url => destination(url, file, context));
    result.set(name, value);
    if (file === "docs/README.md") result.set("_Sidebar.md", legacy ? value : sidebar(value));
  }
  return result;
}

function mark(name, body) {
  // Keep recognizing previously generated sidebars that used Home's hash key.
  const source = name === "_Sidebar.md" ? "Home.md" : name;
  const hash = createHash("sha256").update(source + "\0" + body).digest("hex");
  return body + `\n\n<!-- textflow-wiki:v1 ${hash} -->\n`;
}

function generated(name, text) {
  const match = /\n\n<!-- textflow-wiki:v1 [a-f\d]{64} -->\n$/.exec(text);
  return match && mark(name, text.slice(0, match.index)) === text;
}

export function syncWiki({root = repoRoot, output, repository = defaultRepo, previous, prune = false} = {}) {
  if (!/^[\w.-]+\/[\w.-]+$/.test(repository)) throw new Error("Expected owner/repository");
  root = fs.realpathSync.native(root);
  output = path.resolve(output ?? path.join(root, "out-wiki"));
  const warnings = new Set();
  const current = render(root, repository, warnings);
  const legacy = render(previous ? fs.realpathSync.native(previous) : root, repository, warnings, true);

  // A caller may point to a wiki checkout containing a .git directory, other
  // pages and attachments. Only individual managed Markdown files are touched.
  const checkOutput = dir => {
    const docs = path.join(root, "docs");
    if (inside(docs, dir) || inside(dir, docs) || inside(path.join(root, ".git"), dir)) {
      throw new Error("Wiki output overlaps source: " + dir);
    }
  };
  checkOutput(output);
  fs.mkdirSync(output, {recursive: true});
  if (fs.lstatSync(output).isSymbolicLink()) throw new Error("Linked wiki output");
  checkOutput(fs.realpathSync.native(output));
  const files = new Map();
  for (const entry of fs.readdirSync(output, {withFileTypes: true})) {
    if (!/\.md$/i.test(entry.name)) continue;
    if (files.has(fold(entry.name))) throw new Error("Conflicting output pages: " + entry.name);
    files.set(fold(entry.name), entry.name);
  }
  const changes = [], stale = [];
  const existing = name => {
    const file = path.join(output, name);
    const stat = fs.lstatSync(file);
    if (!stat.isFile() || stat.nlink !== 1) throw new Error("Unsafe wiki file: " + name);
    return read(file);
  };

  // Complete all ownership checks before writing the first page.
  for (const [name, body] of current) {
    const old = files.get(fold(name));
    const content = mark(name, body);
    if (old) {
      if (old !== name) throw new Error("Conflicting output page: " + old);
      const text = existing(name);
      if (text === content) continue;
      if (!generated(name, text) && text !== legacy.get(name) && text !== body) {
        throw new Error("Refusing to overwrite an unrelated or edited wiki page: " + name);
      }
    }
    changes.push({name, content, old});
  }
  if (prune) {
    for (const name of files.values()) {
      if (current.has(name)) continue;
      const stat = fs.lstatSync(path.join(output, name));
      if (!stat.isFile() || stat.nlink !== 1) continue;
      const text = existing(name);
      if (generated(name, text) || text === legacy.get(name)) stale.push(name);
    }
  }
  for (const {name, content, old} of changes) {
    fs.writeFileSync(path.join(output, name), content, {flag: old ? "w" : "wx"});
  }
  for (const name of stale) fs.unlinkSync(path.join(output, name));
  return {pages: current.size, written: changes.length, removed: stale.length, warnings: [...warnings]};
}

function main() {
  const {positionals, values} = parseArgs({
    allowPositionals: true, options: {previous: {type: "string"}, prune: {type: "boolean"}, help: {type: "boolean", short: "h"}}
  });
  const usage = "bun scripts/sync-to-wiki.mjs [output] [--previous <previous checkout>] [--prune]";
  if (values.help) return console.log(usage);
  if (positionals.length > 1) throw new Error(usage);
  const info = syncWiki({output: positionals[0], repository: process.env.GITHUB_REPOSITORY || defaultRepo,
    previous: values.previous, prune: values.prune});
  for (const warning of info.warnings) console.warn("Missing local link: " + warning);
  console.log(`Wiki pages ${info.pages}, updated ${info.written}, removed ${info.removed}.`);
}

if (import.meta.main) {
  try { main(); } catch (error) { console.error(error.message); process.exitCode = 1; }
}
