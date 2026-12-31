use super::*;
use crate::common::root;

#[test]
fn traversal_handles_diamonds_and_test_cycles() {
    let mut edges = Edges::new();
    for (from, to) in [
        ("a", "a"),
        ("a", "b"),
        ("a", "c"),
        ("b", "c"),
        ("b", "d"),
        ("c", "d"),
        ("d", "a"),
    ] {
        edges.entry(from.into()).or_default().insert(to.into());
    }
    let result = Relations::trace(&edges, "a");
    assert_eq!(result.direct, BTreeSet::from(["b".into(), "c".into()]));
    assert_eq!(result.indirect, BTreeSet::from(["d".into()]));
    assert!(Relations::trace(&edges, "leaf").direct.is_empty());
}

#[test]
fn all_packages_have_reviews_and_both_directions_include_local_tools() -> Result<()> {
    let root = root();
    let index = Index::load(metadata(&root.join("Cargo.toml"))?)?;
    for (name, manifest) in &index.manifests {
        let item = index.inspect(manifest)?;
        assert_eq!(&item.package, name);
        assert_eq!(item.guides[0].path, "AGENTS.md");
        assert!(
            item.guides.iter().skip(1).any(|g| g.review.is_some()),
            "Missing {GUIDE_SECTION} for {name}"
        );
        for dep in item.dependencies.direct {
            assert!(index.consumers[&dep].contains(name));
        }
        assert_eq!(item.consumer_tests.len(), item.consumers.direct.len());
    }

    let neural = index.inspect("neural")?;
    assert_eq!(neural.package, "textflow-neural");
    assert!(neural.consumers.direct.contains("textflow-worker-bench"));
    assert!(neural.consumers.indirect.contains("textflow-studio"));
    assert!(neural.consumer_tests.contains(
        &"cargo test --locked --manifest-path tools/inference-bench/worker/Cargo.toml".to_string()
    ));
    assert!(
        index
            .inspect("term-share")?
            .dependencies
            .direct
            .contains("textflow-plugin")
    );
    assert!(
        index
            .inspect("textflow-dist")?
            .local_test
            .ends_with("-p textflow-dist")
    );
    assert!(
        index
            .inspect("apps/native/src/coach.rs")?
            .local_test
            .ends_with("--features capture")
    );

    let pipeline = "crates/textflow-core/src/native/pipeline.rs";
    let item = index.inspect(root.join(pipeline).to_str().unwrap())?;
    assert_eq!(item.target, pipeline);
    assert_eq!(
        item.guides.into_iter().map(|g| g.path).collect::<Vec<_>>(),
        [
            "AGENTS.md",
            "crates/textflow-core/AGENTS.md",
            "crates/textflow-core/src/native/AGENTS.md",
            "crates/textflow-core/src/native/pipeline/AGENTS.md"
        ]
    );
    for target in ["tools/workspace.rs", "plugins/rust", "no-such-member", ".."] {
        assert!(index.inspect(target).is_err(), "Accepted {target}");
    }
    Ok(())
}

#[test]
fn only_review_paragraphs_are_extracted_and_generated_trees_are_skipped() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    for dir in [
        "tools/target",
        "plugins/dist",
        "tools/deprecated",
        "tools/.scratch",
    ] {
        fs::create_dir_all(root.join(dir))?;
        fs::write(root.join(dir).join("Cargo.toml"), "invalid")?;
    }
    assert!(auxiliary(root)?.is_empty());
    let guide = root.join("tools/AGENTS.md");
    fs::write(
        &guide,
        "## 开工前核对\r\n\r\n第一行\r\n第二行\r\n\r\n另一个段落\r\n",
    )?;
    let items = guides(root, Path::new("tools"))?;
    assert_eq!(items[0].review.as_deref(), Some("第一行 第二行"));
    fs::write(guide, "## 开工前核对\n\n## Next\n")?;
    assert!(guides(root, Path::new("tools")).is_err());
    Ok(())
}
