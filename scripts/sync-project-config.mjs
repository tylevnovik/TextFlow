import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const check = process.argv.includes("--check");
const read = name => fs.readFileSync(path.join(root, name), "utf8").replace(/\r\n/g, "\n");
const json = name => JSON.parse(read(name));
const { product } = json("textflow.config.json");
if (!product?.name || !product.identifier || !/^\d+\.\d+\.\d+$/.test(product.version) ||
    product.version.split(".").some(n => Number(n) > 65535)) {
  throw new Error("Expected product.name, product.identifier and a three-part Windows version");
}
const cargo = read("Cargo.toml");
const field = /^(\[workspace\.package\]\nversion = )"[^"]+"$/m;
if (!field.test(cargo)) throw new Error("Cannot find workspace.package.version");
const catalog = json("resources/native-catalog.json");
const manifest = json("resources/bundled_sample_workspace/bundled_workspace.json");
if (catalog.builtin_samples_revision !== manifest.builtin_samples_revision ||
    !Number.isInteger(catalog.builtin_samples_revision) ||
    manifest.seed_format !== "sqlite-delta-v1" || manifest.source_set !== "nasa-ntrs-public" ||
    manifest.project_count !== 3 || !catalog.node_definitions?.length) {
  throw new Error("The project templates and node catalog do not match");
}
const pkg = json("package.json");
pkg.version = product.version;
catalog.product_version = product.version;
const pretty = value => JSON.stringify(value, null, 2) + "\n";
const updates = new Map([
  ["Cargo.toml", cargo.replace(field, '$1"' + product.version + '"')],
  ["package.json", pretty(pkg)],
  ["resources/native-catalog.json", pretty(catalog)]
]);
for (const [name, body] of updates) {
  if (read(name) === body) continue;
  if (check) throw new Error(name + " is out of sync. Run bun run config:sync");
  fs.writeFileSync(path.join(root, name), body);
  console.log("Updated", name);
}
console.log(product.name, product.version, "·", manifest.project_count, "NTRS reference projects");
