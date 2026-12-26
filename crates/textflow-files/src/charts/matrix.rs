use super::{Chart, Result, Sheet, clip, escape, frame, value_text};
use std::{cmp::Reverse, collections::BTreeMap, fmt::Write as _};

/// Pool years before selecting the largest institutions and topics. Use
/// numeric IDs as keys. Topics can legitimately have identical short labels.
pub(super) fn heatmap(sheet: &Sheet<'_>) -> Result<Option<Chart>> {
    let mut orgs = BTreeMap::<String, u64>::new();
    let mut topics = BTreeMap::<String, (String, u64)>::new();
    let mut cells = BTreeMap::<(String, String), u64>::new();
    for i in 0..sheet.count {
        let row = sheet.row(i)?;
        let org = value_text(&row["institution"]);
        let id = value_text(&row["topic_id"]);
        let label = value_text(&row["topic_label"]);
        if org.is_empty() || id.is_empty() {
            continue;
        }
        let n = row["cooccurrence_count"].as_u64().unwrap_or(0);
        *orgs.entry(org.clone()).or_default() += n;
        let column = topics.entry(id.clone()).or_insert((label, 0));
        column.1 += n;
        *cells.entry((org, id)).or_default() += n;
    }
    if orgs.is_empty() {
        return Ok(None);
    }
    let mut orgs = orgs.into_iter().collect::<Vec<_>>();
    orgs.sort_by_key(|r| Reverse(r.1));
    let mut topics = topics.into_iter().collect::<Vec<_>>();
    topics.sort_by_key(|r| Reverse(r.1.1));
    let caption = if orgs.len() > 9 || topics.len() > 6 {
        format!(
            "文档数  ·  {} 家机构取前 {}，{} 个主题取前 {}",
            orgs.len(),
            orgs.len().min(9),
            topics.len(),
            topics.len().min(6)
        )
    } else {
        format!(
            "{} 家机构  ·  {} 个主题  ·  跨年文档数",
            orgs.len(),
            topics.len()
        )
    };
    orgs.truncate(9);
    topics.truncate(6);
    let max = cells.values().copied().max().unwrap_or(1).max(1) as f64;
    let width = 816 / topics.len();
    let height = (460 / orgs.len()).min(114);
    let shift = (460 - height * orgs.len()) / 2;
    let mut body = String::new();
    let _ = write!(body, r#"<g transform="translate(0,{shift})">"#);
    for (c, (id, (label, _))) in topics.iter().enumerate() {
        let x = 330 + c * width + width / 2;
        let _ = write!(
            body,
            r##"<g text-anchor="middle"><title>{}</title><text x="{x}" y="153" font-size="16" fill="#577291">主题 {}</text><text x="{x}" y="179" font-size="19" font-weight="600">{}</text></g>"##,
            escape(label),
            escape(id),
            escape(&clip(label, (width / 20).saturating_sub(1).min(28)))
        );
    }
    for (r, (org, _)) in orgs.iter().enumerate() {
        let y = 191 + r * height;
        let _ = write!(
            body,
            r#"<text x="313" y="{}" font-size="19" text-anchor="end"><title>{}</title>{}</text>"#,
            y + height / 2 + 6,
            escape(org),
            escape(&clip(org, if org.is_ascii() { 25 } else { 13 }))
        );
        for (c, (id, (label, _))) in topics.iter().enumerate() {
            let n = cells.get(&(org.clone(), id.clone())).copied().unwrap_or(0);
            let shade = (n as f64 / max).sqrt();
            let tint = |a: f64, b: f64| (a + (b - a) * shade).round() as u8;
            let fill = format!(
                "#{:02x}{:02x}{:02x}",
                tint(242., 7.),
                tint(248., 84.),
                tint(253., 181.)
            );
            let ink = if shade > 0.68 { "#ffffff" } else { "#173450" };
            let x = 330 + c * width;
            let _ = write!(
                body,
                r#"<g><title>{} · {} · {n}</title><rect x="{x}" y="{y}" rx="8" width="{}" height="{}" fill="{fill}"/><text x="{}" y="{}" text-anchor="middle" fill="{ink}" font-size="20" font-weight="600">{n}</text></g>"#,
                escape(org),
                escape(label),
                width - 5,
                height - 5,
                x + (width - 5) / 2,
                y + height / 2 + 5
            );
        }
    }
    body.push_str("</g>");
    Ok(Some(Chart {
        key: "institution_topic_heatmap".into(),
        svg: frame("机构与主题", &caption, &body),
    }))
}
