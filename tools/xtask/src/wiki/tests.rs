use super::*;

struct Fixture {
    root: tempfile::TempDir,
    out: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let out = root.path().join("out-wiki");
        Ok(Self { root, out })
    }

    fn write(&self, file: &str, body: &str) -> Result<()> {
        let path = self.root.path().join(file);
        fs::create_dir_all(path.parent().unwrap())?;
        Ok(fs::write(path, body)?)
    }

    fn read(&self, path: &str) -> Result<String> {
        Ok(fs::read_to_string(self.out.join(path))?)
    }

    fn sync(&self, prune: bool) -> Result<Report> {
        sync(self.root.path(), &self.out, "owner/repo", None, prune)
    }
}

#[test]
fn flatten_pages_rewrite_local_links_and_keep_code() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        INDEX,
        r#"# 文档
[设计](adr/note.md#选择 "示例")
[源代码](../src/lib.rs#L32)
[目录](../src/)
![截图](screens/a%20b.png?raw=1)
[截图]: <screens/a b.png> "示例"
<img src="screens/a%20b.png">
<a href='adr/note.md'>链接</a>
[主页](#文档)
[外链](https://example.org/n.md)
[发送邮件](mailto:test@example.org)
[资源](//example.org/x.png)
[缺失](missing.md)
`[示例](adr/note.md)`
```markdown
[不转换](adr/note.md)
```
    [代码](adr/note.md)
[根目录](/docs/)
[再次](missing.md)"#,
    )?;
    f.write(
        "docs/adr/note.md",
        "[返回](../README.md) · [仓库](../../README.md) · [其他](./part/说明.md)",
    )?;
    f.write("docs/adr/part/说明.md", "# More")?;
    f.write("docs/screens/a b.png", "test")?;
    f.write("src/lib.rs", "test")?;
    f.write("README.md", "test")?;
    let report = f.sync(false)?;
    assert_eq!((report.pages, report.written, report.removed), (4, 4, 0));
    assert_eq!(
        report.warnings,
        BTreeSet::from(["docs/README.md → missing.md".into()])
    );
    let home = f.read("Home.md")?;
    assert_eq!(f.read(SIDEBAR)?, home);
    for fragment in [
        r#"[设计](adr-note#选择 "示例")"#,
        "[源代码](https://github.com/owner/repo/blob/main/src/lib.rs#L32)",
        "[目录](https://github.com/owner/repo/tree/main/src)",
        "![截图](https://raw.githubusercontent.com/owner/repo/main/docs/screens/a%20b.png?raw=1)",
        r#"[截图]: <https://raw.githubusercontent.com/owner/repo/main/docs/screens/a%20b.png> "示例""#,
        r#"<img src="https://raw.githubusercontent.com/owner/repo/main/docs/screens/a%20b.png">"#,
        "<a href='adr-note'>链接</a>",
        "(#文档)",
        "(https://example.org/n.md)",
        "(mailto:test@example.org)",
        "(//example.org/x.png)",
        "(missing.md)",
        "`[示例](adr/note.md)`",
        "[不转换](adr/note.md)",
        "    [代码](adr/note.md)",
        "[根目录](Home)",
    ] {
        assert!(home.contains(fragment), "missing {fragment} in {home}");
    }
    assert!(f.read("adr-note.md")?.contains(
        "[返回](Home) · [仓库](https://github.com/owner/repo/blob/main/README.md) · [其他](adr-part-%E8%AF%B4%E6%98%8E)"
    ));
    assert_eq!(f.sync(false)?.written, 0);
    Ok(())
}

#[test]
fn sidebar_follows_index_and_leaves_descriptions_on_home() -> Result<()> {
    let f = Fixture::new()?;
    f.write(INDEX, "# Start\n\nIntro\n\n## Guides\n\n- [One](sub/page.md#example) · A longer guide\n- [Two](../file.md) · Source")?;
    f.write("docs/sub/page.md", "## Example")?;
    f.write("file.md", "File")?;
    f.write("out-wiki/_Sidebar.md", "# Start\n\nIntro\n\n## Guides\n\n- [One](sub-page#example) · A longer guide\n- [Two](https://github.com/tylevnovik/TextFlow/blob/main/file.md) · Source")?;
    f.sync(false)?;
    let home = f.read("Home.md")?;
    assert!(home.contains("Intro") && home.contains("A longer guide"));
    let nav = f.read(SIDEBAR)?;
    assert_eq!(
        nav.split_once("\n\n<!--").unwrap().0,
        "**[TextFlow Studio](Home)**\n\n## Guides\n\n- [One](sub-page#example)\n- [Two](https://github.com/owner/repo/blob/main/file.md)\n"
    );
    assert_eq!(f.sync(false)?.written, 0);
    Ok(())
}

#[test]
fn nested_index_expands_siblings_once_and_uses_reading_order() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        INDEX,
        "## Guides\n- [Sub](sub/) · More\n- [Other](sub/other.md) · Already listed",
    )?;
    f.write(
        "docs/sub/README.md",
        "[A note](z.md#part)\n| [Last](z.md) | [First](a.md) | [Again](other.md) |",
    )?;
    f.write("docs/sub/z.md", "# End")?;
    f.write("docs/sub/a.md", "# Start")?;
    f.write("docs/sub/new.md", "# New page")?;
    f.write("docs/sub/other.md", "# Other page")?;
    f.write("docs/subset/not-in-section.md", "# Outside")?;
    f.sync(false)?;
    let nav = f.read(SIDEBAR)?;
    assert_eq!(
        nav.split_once("\n\n<!--").unwrap().0,
        "**[TextFlow Studio](Home)**\n\n## Guides\n\n- [Sub](sub-README)\n  - [Last](sub-z)\n  - [First](sub-a)\n  - [New page](sub-new)\n- [Other](sub-other)\n"
    );
    assert!(!f.read("Home.md")?.contains("sub-z"));
    Ok(())
}

#[test]
fn prune_only_unchanged_generated_pages() -> Result<()> {
    let f = Fixture::new()?;
    f.write(INDEX, "# Home")?;
    f.write("docs/old.md", "remove this page")?;
    f.write("docs/edited.md", "never overwrite manual edits")?;
    f.write("out-wiki/custom.md", "unmanaged")?;
    f.write("out-wiki/.git/config", "untouched")?;
    f.write("out-wiki/attachments/image.png", "untouched")?;
    f.sync(false)?;
    fs::remove_file(f.root.path().join("docs/old.md"))?;
    fs::remove_file(f.root.path().join("docs/edited.md"))?;
    f.write(
        "out-wiki/edited.md",
        &format!("edited\n{}", f.read("edited.md")?),
    )?;
    f.write(INDEX, "# Changed")?;
    assert_eq!(f.sync(false)?.removed, 0);
    assert_eq!(f.sync(true)?.removed, 1);
    assert!(f.read("edited.md")?.starts_with("edited\n"));
    assert_eq!(f.read("custom.md")?, "unmanaged");
    assert_eq!(f.read(".git/config")?, "untouched");
    assert_eq!(f.read("attachments/image.png")?, "untouched");
    assert!(f.read("Home.md")?.starts_with("# Changed"));
    Ok(())
}

#[test]
fn adopt_legacy_pages_only_on_exact_previous_checkout_match() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "before/docs/README.md",
        "[Old](sub/a.md) · [src](../README.md)",
    )?;
    f.write("before/docs/sub/a.md", "Old content")?;
    f.write("before/README.md", "Old root document")?;
    f.write(INDEX, "New version")?;
    f.write(
        "out-wiki/Home.md",
        "[Old](sub-a) · [src](https://github.com/tylevnovik/TextFlow/blob/main/README.md)",
    )?;
    f.write("out-wiki/sub-a.md", "Old content")?;
    assert!(f.sync(false).unwrap_err().to_string().contains("Refusing"));
    let root = f.root.path();
    let report = sync(root, &f.out, DEFAULT_REPO, Some(&root.join("before")), true)?;
    assert_eq!(report.removed, 1);
    assert!(f.read("Home.md")?.starts_with("New version"));
    Ok(())
}

#[test]
fn manual_edits_prevent_all_changes() -> Result<()> {
    let f = Fixture::new()?;
    f.write(INDEX, "original")?;
    f.write("docs/z.md", "z")?;
    f.sync(false)?;
    f.write(INDEX, "new version")?;
    f.write("out-wiki/z.md", &format!("manual\n{}", f.read("z.md")?))?;
    assert!(f.sync(true).unwrap_err().to_string().contains("z.md"));
    assert!(f.read("Home.md")?.starts_with("original"));
    assert!(f.read("z.md")?.starts_with("manual"));
    Ok(())
}

#[test]
fn reject_overlaps_and_flattened_name_collisions() -> Result<()> {
    let f = Fixture::new()?;
    f.write(INDEX, "start")?;
    let root = f.root.path();
    for path in [
        root.join("docs"),
        root.to_owned(),
        root.join("docs/out"),
        root.join(".git/tmp"),
    ] {
        let err = sync(root, &path, DEFAULT_REPO, None, false).unwrap_err();
        assert!(err.to_string().contains("overlaps"), "{err}");
    }
    assert!(!root.join("docs/out").exists());
    f.write("docs/adr/note.md", "sub")?;
    f.write("docs/adr-note.md", "flat")?;
    assert!(
        f.sync(false)
            .unwrap_err()
            .to_string()
            .contains("conflicting")
    );
    assert!(!f.out.exists());
    assert_eq!(fold("Sub-é.MD"), fold("sub-e\u{301}.md"));
    Ok(())
}

#[test]
fn refuse_hard_links_and_maintain_published_marks() -> Result<()> {
    let f = Fixture::new()?;
    f.write(INDEX, "start")?;
    f.sync(false)?;
    let old = f.read("Home.md")?;
    assert_eq!(
        old,
        "start\n\n<!-- textflow-wiki:v1 a7ce269d31600e965b9a37690d2687c36108ace2d8d34ce9a401a4d486b8106e -->\n"
    );
    fs::hard_link(f.out.join("Home.md"), f.root.path().join("other"))?;
    f.write(INDEX, "next")?;
    assert!(
        f.sync(false)
            .unwrap_err()
            .to_string()
            .contains("Unsafe wiki file")
    );
    assert_eq!(f.read("Home.md")?, old);
    Ok(())
}

#[test]
fn checked_in_docs_generate_stable_flat_checkout() -> Result<()> {
    let f = Fixture::new()?;
    let root = root();
    let docs = root.join("docs");
    let pages: Vec<_> = WalkDir::new(&docs)
        .into_iter()
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|entry| {
            entry.file_type().is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        })
        .collect();
    let report = sync(&root, &f.out, DEFAULT_REPO, None, false)?;
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(report.pages, pages.len() + 1);
    assert_eq!(fs::read_dir(&f.out)?.count(), report.pages);
    let nav = f.read(SIDEBAR)?;
    assert!(nav.contains("[TextFlow Studio](Home)"));
    assert!(!nav.contains(" · "));
    for entry in pages {
        let name = entry.path().strip_prefix(&docs)?;
        if name == Path::new("README.md") {
            continue;
        }
        let page = name
            .with_extension("")
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "-");
        assert!(
            nav.contains(&format!("]({page})")),
            "{page} missing in sidebar"
        );
    }
    let next = sync(&root, &f.out, DEFAULT_REPO, None, true)?;
    assert_eq!((next.written, next.removed), (0, 0));
    Ok(())
}
