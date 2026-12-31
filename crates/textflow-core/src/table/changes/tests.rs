use super::*;

#[test]
fn combined_marks_emoji_insertions_and_long_context_never_split_a_grapheme() {
    let long = "前".repeat(1000);
    let a = format!("{long}e\u{301}👩‍🔬生物，数据");
    let b = format!("{long}e\u{301}👨‍🔬生物 数据");
    let d = text("clean", &a, &b, None).unwrap();
    assert_eq!(d.positions.len(), 2);
    assert_eq!(d.positions[0].before, 1002);
    assert_eq!(d.positions[0].after_len, 1);
    let f = d.pair.before;
    assert!(f.clipped);
    assert_eq!(&f.text[f.ranges[0].clone()], "👩‍🔬");
    assert_eq!(&f.text[f.ranges[1].clone()], "，");
    let d = text("pure", "a", "ba", None).unwrap();
    assert!(d.pair.before.ranges.is_empty());
    assert_eq!(d.pair.after.ranges, vec![0..1]);
    assert_eq!(d.positions[0].before_len, 0);
    let d = text("wide", &"一".repeat(5000), &"二".repeat(5000), None).unwrap();
    assert!(d.pair.grouped && d.pair.before.clipped);
    assert_eq!(d.positions[0].before_len, 5000);
}
#[test]
fn filter_uses_actual_removal_indexes_even_with_duplicate_values() -> Result<()> {
    let a = ["雪", "雪", "水"].map(str::to_owned);
    let b = ["雪", "云"].map(str::to_owned);
    let d = tokens("dictionary", &a, &b, Some(&[0]), None)?;
    assert_eq!(d.positions[0].before, 1);
    assert_eq!(d.positions[0].after_len, 0);
    assert_eq!(d.positions[1].before, 3);
    assert_eq!(d.pair.before.ranges, vec![0..3, 10..13]);
    assert_eq!(d.pair.after.ranges, vec![5..8]);
    assert!(tokens("dictionary", &a, &b, Some(&[3]), None).is_err());
    Ok(())
}

#[test]
fn navigate_long_punctuation_and_overlapping_positions() -> Result<()> {
    let a = "保护消费者权益，维护市场秩序。\n".repeat(480);
    let b = a.replace('，', " ").replace("。\n", " ");
    let jump = Jump {
        phase: "clean".into(),
        by: By::Change,
        at: 900,
    };
    let d = text("clean", &a, &b, Some(&jump))?;
    assert!(!d.pair.grouped);
    assert_eq!(d.positions.len(), 960);
    let old = d.pair.before;
    assert_eq!(old.first, Some(d.positions[899].before));
    assert_eq!(&old.text[old.ranges[0].clone()], "。\n");
    let req = |by, at| Jump {
        phase: "clean".into(),
        by,
        at,
    };
    let p = |by, at| text("clean", &a, &b, Some(&req(by, at)));
    let d = p(By::After, 4570)?;
    let next = p(By::Before, d.pair.before.first.unwrap())?;
    assert_eq!(next.pair.after.first, Some(4570));
    assert!(p(By::Change, 961).is_err());
    assert!(p(By::Before, 0).is_err());
    assert!(p(By::After, usize::MAX).is_err());
    Ok(())
}

#[test]
fn insertion_and_removal_anchors_are_not_treated_as_equal_runs() -> Result<()> {
    let a = "原始内容";
    let b = "新添原始容";
    let j = |by, at| Jump {
        phase: "clean".into(),
        by,
        at,
    };
    let starts = |by, at| -> Result<_> {
        let p = text("clean", a, b, Some(&j(by, at)))?.pair;
        Ok([p.before.first, p.after.first])
    };
    assert_eq!(starts(By::After, 2)?, [Some(1), Some(2)]);
    assert_eq!(starts(By::Before, 1)?, [Some(1), Some(3)]);
    assert_eq!(starts(By::Before, 3)?, [Some(3), Some(5)]);
    assert_eq!(starts(By::After, 5)?, [Some(4), Some(5)]);
    Ok(())
}
