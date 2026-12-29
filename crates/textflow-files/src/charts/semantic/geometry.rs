use super::{DocumentLabels, PALETTE, Result, Sheet, caption, clip, escape, first, frame};
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write as _};

pub(super) fn short_id(id: &str) -> String {
    if id.chars().count() <= 10 {
        return id.to_owned();
    }
    let mut tail = id.chars().rev().take(5).collect::<Vec<_>>();
    tail.reverse();
    format!(
        "{}…{}",
        id.chars().take(4).collect::<String>(),
        tail.into_iter().collect::<String>()
    )
}

fn group_color(id: i64) -> &'static str {
    if id < 0 {
        "#899BAF"
    } else {
        PALETTE[id as usize % PALETTE.len()]
    }
}

pub(super) fn scatter(s: &Sheet<'_>, labels: DocumentLabels) -> Result<Option<String>> {
    let mut method = "投影";
    let mut points = Vec::new();
    let mut groups = BTreeMap::<i64, usize>::new();
    let mut bounds = [(f64::MAX, f64::MIN); 2];
    let mut valid = 0;
    let topics =
        !s.fields.iter().any(|k| k == "cluster_id") && s.fields.iter().any(|k| k == "topic_id");
    let group = if topics { "topic_id" } else { "cluster_id" };
    let step = s.count.div_ceil(6000).max(1);
    for i in 0..s.count {
        let row = s.row(i)?;
        let (Some(x), Some(y)) = (row["x"].as_f64(), row["y"].as_f64()) else {
            continue;
        };
        let id = row[group].as_i64().unwrap_or(0);
        *groups.entry(id).or_default() += 1;
        for (axis, v) in [x, y].into_iter().enumerate() {
            bounds[axis].0 = bounds[axis].0.min(v);
            bounds[axis].1 = bounds[axis].1.max(v);
        }
        if valid == 0 {
            method = match row["method"].as_str() {
                Some("umap") => "UMAP",
                Some("pca") => "PCA",
                _ => "投影",
            };
        }
        if valid % step == 0 {
            let name = if labels.hidden(i) {
                DocumentLabels::row_label(i)
            } else {
                format!(
                    "{} · {}",
                    caption(labels.text(first(&row, &["unit_id", "doc_id"])), 84),
                    caption(labels.text(first(&row, &["title"])), 72)
                )
            };
            points.push((x, y, id, name));
        }
        valid += 1;
    }
    if points.is_empty() {
        return Ok(None);
    }
    let mut body = String::new();
    let _ = write!(
        body,
        r##"<rect x="45" y="148" width="856" height="490" rx="16" fill="#F6F9FC"/>"##
    );
    for i in 1..6 {
        let _ = write!(
            body,
            r##"<path d="M55 {}H891M{} 158V628" stroke="#E0E9F2" stroke-width="1.5"/>"##,
            156 + i * 79,
            53 + i * 140
        );
    }
    let scale = |v: f64, (lo, hi): (f64, f64)| if hi > lo { (v - lo) / (hi - lo) } else { 0.5 };
    let radius = match valid {
        0..=80 => 10,
        81..=300 => 8,
        301..=1500 => 6,
        _ => 4,
    };
    for (x, y, id, name) in &points {
        let cx = 71. + 804. * scale(*x, bounds[0]);
        let cy = 612. - 438. * scale(*y, bounds[1]);
        let _ = write!(
            body,
            r##"<circle cx="{cx:.2}" cy="{cy:.2}" r="{radius}" fill="{}" fill-opacity=".78" stroke="#fff" stroke-width="1"><title>{name} (X {x:.4} · Y {y:.4})</title></circle>"##,
            group_color(*id)
        );
    }
    let mut labels: Vec<_> = groups.into_iter().collect();
    labels.sort_by_key(|x| std::cmp::Reverse(x.1));
    let _ = write!(
        body,
        r##"<text x="938" y="171" font-size="20" fill="#536E8B">颜色</text><text x="1148" y="171" text-anchor="end" font-size="20" fill="#536E8B">点数</text>"##
    );
    for (at, &(g, count)) in labels.iter().take(9).enumerate() {
        let y = 207 + 47 * at;
        let name = match g {
            0 => "全部".to_owned(),
            -1 => "未归组".to_owned(),
            _ if topics => format!("主题 {g}"),
            _ => format!("组 {g}"),
        };
        let _ = write!(
            body,
            r##"<circle cx="946" cy="{y}" r="8" fill="{}"/><text x="966" y="{}" font-size="19">{}</text>
<text x="1148" y="{}" text-anchor="end" font-size="19" fill="#526A86">{count}</text>"##,
            group_color(g),
            y + 6,
            caption(&name, 6),
            y + 6
        );
    }
    if labels.len() > 9 {
        let _ = write!(
            body,
            r##"<text x="938" y="630" font-size="17" fill="#617792">另有 {} 组</text>"##,
            labels.len() - 9
        );
    }
    let caption = if step > 1 {
        format!("{method} · 每 {step} 项取一点 · 共 {valid} 项")
    } else {
        format!("{method}  ·  {valid} 个点  ·  二维投影")
    };
    Ok(Some(frame("语义地图", &caption, &body)))
}

fn endpoint(row: &Value, target: bool) -> (&str, &str) {
    let fields = if target {
        ["target_unit_id", "target_doc_id", "target_title"]
    } else {
        ["source_unit_id", "source_doc_id", "source_title"]
    };
    (first(row, &fields[..2]), first(row, &fields[2..]))
}

pub(super) fn network(s: &Sheet<'_>, key: &str, labels: DocumentLabels) -> Result<Option<String>> {
    let mut degree = BTreeMap::<String, usize>::new();
    for i in 0..s.count {
        let row = s.row(i)?;
        let a = endpoint(&row, false).0;
        let b = endpoint(&row, true).0;
        if a.is_empty() || b.is_empty() || a == b || !row["similarity"].is_number() {
            continue;
        }
        for label in [a, b] {
            if let Some(count) = degree.get_mut(label) {
                *count += 1;
            } else {
                degree.insert(label.to_owned(), 1);
            }
        }
    }
    let Some((center, n)) = degree.into_iter().max_by_key(|(_, n)| *n) else {
        return Ok(None);
    };
    let mut name = String::new();
    let mut visible_center = false;
    let mut edges: Vec<(f64, String, String)> = Vec::new();
    for i in 0..s.count {
        let row = s.row(i)?;
        let Some(score) = row["similarity"].as_f64() else {
            continue;
        };
        let [a, b] = [endpoint(&row, false), endpoint(&row, true)];
        if a.0.is_empty() || b.0.is_empty() || a.0 == b.0 {
            continue;
        }
        let (focus, other) = if a.0 == center {
            (a, b)
        } else if b.0 == center {
            (b, a)
        } else {
            continue;
        };
        if !labels.hidden(i) {
            visible_center = true;
            if name.is_empty() {
                name = clip(focus.1, 64);
            }
        }
        let at = edges.partition_point(|item| item.0 >= score);
        if at < 8 {
            let endpoint = if labels.hidden(i) {
                (score, DocumentLabels::row_label(i), "预览外单元".into())
            } else {
                (score, labels.text(other.0).to_owned(), clip(other.1, 80))
            };
            edges.insert(at, endpoint);
            edges.truncate(8);
        }
    }
    let center = if visible_center {
        labels.text(&center)
    } else {
        "中心单元"
    };
    let m = edges.len();
    let mut paths = String::new();
    let mut labels = String::new();
    let _ = write!(
        labels,
        r##"<g><title>{}</title>
<rect x="464" y="343" width="272" height="104" rx="28" fill="#175CC0"/>
<text x="600" y="386" text-anchor="middle" fill="white" font-size="22" font-weight="600">{}</text>
<text x="600" y="420" text-anchor="middle" fill="#DBEAFE" font-size="18">{}</text></g>"##,
        caption(center, 80),
        caption(&short_id(center), 10),
        if name.is_empty() {
            format!("{n} 条关系")
        } else {
            caption(&name, 11)
        }
    );
    for (i, (v, id, title)) in edges.into_iter().enumerate() {
        let right = i % 2 == 1;
        let count = if right { m / 2 } else { m.div_ceil(2) };
        let y = 395 + ((i / 2 * 2 + 1) as i64 - count as i64) * 61;
        let (x, start, stop, bend) = if right {
            (823, 736, 823, 780)
        } else {
            (47, 464, 377, 421)
        };
        let color = if v < 0. { "#C55167" } else { PALETTE[1] };
        let width = 1. + 5. * v.abs().min(1.);
        let _ = write!(
            paths,
            r##"<path d="M{start} 395 C{bend} 395 {bend} {y} {stop} {y}" fill="none" stroke="{color}" stroke-opacity=".7" stroke-width="{width:.2}"/>"##
        );
        let _ = write!(
            labels,
            r##"<g transform="translate({x},{y})"><title>{} · {} · {v:.6}</title>
<rect y="-39" width="330" height="78" rx="15" fill="#F3F7FB" stroke="#DCE7F1" stroke-width="1"/>
<text x="17" y="-4" font-size="19" font-weight="600">{}</text>
<text x="313" y="-4" font-size="19" text-anchor="end" fill="{color}">{v:.4}</text>
<text x="17" y="22" font-size="17" fill="#526A86">{}</text></g>"##,
            caption(&id, 80),
            escape(&title),
            caption(&short_id(&id), 10),
            if title.is_empty() {
                caption(&id, 16)
            } else {
                caption(&title, 16)
            }
        );
    }
    paths.push_str(&labels);
    let heading = if key == "semantic_duplicates" {
        "疑似重复"
    } else {
        "语义近邻网络"
    };
    let subtitle = format!("连接数最高的单元  ·  显示 {m} / {n} 条关系  ·  余弦相似度");
    Ok(Some(frame(heading, &subtitle, &paths)))
}
