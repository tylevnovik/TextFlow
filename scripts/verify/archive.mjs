// TextFlow's Windows packages and exported XLSX files are conventional
// single-volume ZIPs using deflate/store. Validate all entries, and let the
// caller select any bytes it needs. Archive names are never extraction paths.
import { crc32, inflateRawSync } from "node:zlib";
import { check, utf8 } from "./acceptance.mjs";

export function readZip(bytes, visit) {
  const u16 = at => bytes.readUInt16LE(at);
  const u32 = at => bytes.readUInt32LE(at);
  const end = bytes.lastIndexOf(Buffer.from("504b0506", "hex"));
  check(end >= 0 && end + 22 + u16(end + 20) === bytes.length, "invalid ZIP end");
  const count = u16(end + 10);
  const start = u32(end + 16);
  check(u32(end + 4) === 0 && u16(end + 8) === count && count < 65535 &&
    start + u32(end + 12) === end, "unsupported ZIP directory");
  let next = start;
  const names = new Set();
  for (let n = 0; n < count; n++) {
    const pos = next;
    check(pos + 46 <= end && u32(pos) === 0x02014b50, "invalid ZIP entry");
    const flags = u16(pos + 8), method = u16(pos + 10);
    const compressed = u32(pos + 20), length = u32(pos + 24);
    const nameSize = u16(pos + 28);
    const local = u32(pos + 42);
    next += 46 + nameSize + u16(pos + 30) + u16(pos + 32);
    check(next <= end && !(flags & 1) && (method === 8 || method === 0), "unsupported ZIP entry");
    const name = utf8(bytes.subarray(pos + 46, pos + 46 + nameSize));
    check(name && !name.startsWith("/") && !/[\\:\0]/.test(name) &&
      name.split("/").every(part => part !== ".." && part !== "."), "unsafe ZIP entry");
    check(!names.has(name.toLowerCase()), "duplicate ZIP entry");
    names.add(name.toLowerCase());
    check(local + 30 <= start && u32(local) === 0x04034b50 && u16(local + 8) === method &&
      u16(local + 6) === flags && u16(local + 26) === nameSize &&
      utf8(bytes.subarray(local + 30, local + 30 + nameSize)) === name, "ZIP header mismatch");
    const offset = local + 30 + nameSize + u16(local + 28);
    check(offset + compressed <= start && length < 0xffffffff, "truncated ZIP entry");
    const raw = bytes.subarray(offset, offset + compressed);
    const data = method === 0 ? raw : inflateRawSync(raw, { maxOutputLength: Math.max(1, length) });
    check(data.length === length && crc32(data) === u32(pos + 16), "ZIP size/CRC mismatch in " + name);
    visit(name, data);
  }
  check(next === end, "invalid ZIP record count");
}
