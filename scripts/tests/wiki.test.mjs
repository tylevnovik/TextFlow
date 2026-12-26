import { test, expect } from "bun:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { syncWiki } from "../sync-to-wiki.mjs";

function fixture(run) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "textflow-wiki-"));
  const output = path.join(root, "out-wiki");
  const files = new Set(), dirs = new Set([root, output]);
  const write = (relative, body) => {
    const file = path.join(root, relative);
    files.add(file);
    for (let dir = path.dirname(file); dir !== root; dir = path.dirname(dir)) dirs.add(dir);
    fs.mkdirSync(path.dirname(file), {recursive: true});
    fs.writeFileSync(file, body);
  };
  const read = name => fs.readFileSync(path.join(output, name), "utf8");
  try {
    run({root, output, write, read, sync: options => syncWiki({root, ...options})});
  } finally {
    // Only specific fixture files and the flat pages generated in this test.
    if (fs.existsSync(output)) {
      for (const file of fs.readdirSync(output, {withFileTypes: true})) {
        if (file.isFile() && file.name.endsWith(".md")) files.add(path.join(output, file.name));
      }
    }
    for (const file of files) if (fs.existsSync(file)) fs.unlinkSync(file);
    for (const dir of [...dirs].sort((a, b) => b.length - a.length)) if (fs.existsSync(dir)) fs.rmdirSync(dir);
  }
}

test("flat Wiki pages keep titles, anchors and code and resolve images and repository links", () => {
  fixture(({write, read, sync}) => {
    write("docs/README.md", [
      "# 文档", '[设计](adr/note.md#选择 "示例")', "[源代码](../src/lib.rs#L32)", "[目录](../src/)",
      "![截图](screens/a%20b.png?raw=1)", "[截图]: <screens/a b.png> \"示例\"",
      '<img src="screens/a%20b.png">', "[主页](#文档)", "[外链](https://example.org/n.md)",
      "[发送邮件](mailto:test@example.org)", "[资源](//example.org/x.png)", "[缺失](missing.md)",
      "`[示例](adr/note.md)`", "```markdown", "[不转换](adr/note.md)", "```"
    ].join("\n"));
    write("docs/adr/note.md", "[返回](../README.md) · [仓库](../../README.md) · [其他](./part/说明.md)");
    write("docs/adr/part/说明.md", "# More");
    write("docs/screens/a b.png", "test");
    write("src/lib.rs", "test");
    write("README.md", "test");
    const options = {repository: "owner/repo"};
    const first = sync(options);
    expect(first).toEqual({pages: 4, written: 4, removed: 0, warnings: ["docs/README.md → missing.md"]});
    const home = read("Home.md").split("\n\n<!--")[0];
    expect(read("_Sidebar.md")).toBe(read("Home.md"));
    expect(home).toContain('[设计](adr-note#选择 "示例")');
    expect(home).toContain("[源代码](https://github.com/owner/repo/blob/main/src/lib.rs#L32)");
    expect(home).toContain("[目录](https://github.com/owner/repo/tree/main/src)");
    expect(home).toContain("![截图](https://raw.githubusercontent.com/owner/repo/main/docs/screens/a%20b.png?raw=1)");
    expect(home).toContain('[截图]: <https://raw.githubusercontent.com/owner/repo/main/docs/screens/a%20b.png> "示例"');
    expect(home).toContain('<img src="https://raw.githubusercontent.com/owner/repo/main/docs/screens/a%20b.png">');
    for (const url of ["#文档", "https://example.org/n.md", "mailto:test@example.org", "//example.org/x.png", "missing.md"]) {
      expect(home).toContain("(" + url + ")");
    }
    expect(home).toContain("`[示例](adr/note.md)`");
    expect(home).toContain("[不转换](adr/note.md)");
    expect(read("adr-note.md")).toContain("[返回](Home) · [仓库](https://github.com/owner/repo/blob/main/README.md) · [其他](adr-part-%E8%AF%B4%E6%98%8E)");
    expect(sync(options).written).toBe(0);
  });
});

test("the sidebar follows the index and keeps descriptions on Home", () => {
  fixture(({write, read, sync}) => {
    write("docs/README.md", "# Start\n\nIntro\n\n## Guides\n\n- [One](sub/page.md#example) · A longer guide\n- [Two](../file.md) · Source");
    write("docs/sub/page.md", "## Example");
    write("file.md", "File");
    const repository = "user/example";
    const previousHome = "# Start\n\nIntro\n\n## Guides\n\n- [One](sub-page#example) · A longer guide\n- [Two](https://github.com/tylevnovik/TextFlow/blob/main/file.md) · Source";
    write("out-wiki/_Sidebar.md", previousHome);
    sync({repository});
    expect(read("Home.md")).toContain("Intro");
    expect(read("Home.md")).toContain("A longer guide");
    const navigation = read("_Sidebar.md").split("\n\n<!--")[0];
    expect(navigation).toBe("**[TextFlow Studio](Home)**\n\n## Guides\n\n- [One](sub-page#example)\n- [Two](https://github.com/user/example/blob/main/file.md)\n");
    expect(sync({repository}).written).toBe(0);
  });
});

test("pruning affects only known, unchanged generated pages", () => {
  fixture(({root, write, read, sync}) => {
    write("docs/README.md", "# Home");
    write("docs/old.md", "remove this page");
    write("docs/edited.md", "never overwrite manual edits");
    write("out-wiki/custom.md", "unmanaged");
    write("out-wiki/.git/config", "untouched");
    write("out-wiki/attachments/image.png", "untouched");
    sync();
    fs.unlinkSync(path.join(root, "docs/old.md"));
    fs.unlinkSync(path.join(root, "docs/edited.md"));
    write("out-wiki/edited.md", "edited\n" + read("edited.md"));
    write("docs/README.md", "# Changed");
    expect(sync().removed).toBe(0);
    expect(sync({prune: true}).removed).toBe(1);
    expect(read("edited.md")).toStartWith("edited\n");
    expect(read("custom.md")).toBe("unmanaged");
    expect(read(".git/config")).toBe("untouched");
    expect(read("attachments/image.png")).toBe("untouched");
    expect(read("Home.md")).toStartWith("# Changed");
  });
});

test("legacy pages are adopted only on exact previous source match", () => {
  fixture(({root, write, read, sync}) => {
    write("before/docs/README.md", "[Old](sub/a.md) · [src](../README.md)");
    write("before/docs/sub/a.md", "Old content");
    write("before/README.md", "Old root document");
    write("docs/README.md", "New version");
    write("out-wiki/Home.md", "[Old](sub-a) · [src](https://github.com/tylevnovik/TextFlow/blob/main/README.md)");
    write("out-wiki/sub-a.md", "Old content");
    expect(() => sync()).toThrow("Refusing");
    expect(sync({previous: path.join(root, "before"), prune: true}).removed).toBe(1);
    expect(read("Home.md")).toStartWith("New version");
  });
});

test("a manual edit fails before changing any other page", () => {
  fixture(({write, read, sync}) => {
    write("docs/README.md", "original");
    write("docs/z.md", "z");
    sync();
    write("docs/README.md", "new version");
    write("out-wiki/z.md", "manual\n" + read("z.md"));
    expect(() => sync({prune: true})).toThrow("z.md");
    expect(read("Home.md")).toStartWith("original");
    expect(read("z.md")).toStartWith("manual");
  });
});

test("no output inside docs, and a flattened name collision fails before writing", () => {
  fixture(({root, output, write, sync}) => {
    write("docs/README.md", "start");
    expect(() => sync({output: path.join(root, "docs")})).toThrow("overlaps");
    expect(() => sync({output: root})).toThrow("overlaps");
    write("docs/adr/note.md", "sub");
    write("docs/adr-note.md", "flat");
    expect(() => sync()).toThrow("conflicting");
    expect(fs.existsSync(output)).toBe(false);
  });
});

test("the repository's Markdown tree generates a stable flat checkout in private scratch", () => {
  fixture(({output, read}) => {
    const root = path.resolve(import.meta.dir, "../..");
    const files = fs.readdirSync(path.join(root, "docs"), {recursive: true}).filter(name => /\.md$/i.test(name));
    const report = syncWiki({root, output});
    expect(report.pages).toBe(files.length + 1);
    expect(fs.readdirSync(output)).toHaveLength(report.pages);
    const nav = read("_Sidebar.md");
    expect(nav).toContain("[TextFlow Studio](Home)");
    expect(nav).not.toContain(" · ");
    for (const file of files) {
      if (file === "README.md") continue;
      const page = file.slice(0, -3).replace(/[\\/]/g, "-");
      expect(nav).toContain("](" + page + ")");
    }
    expect(syncWiki({root, output, prune: true})).toMatchObject({written: 0, removed: 0});
    expect(report.warnings).toEqual([]);
  });
});
