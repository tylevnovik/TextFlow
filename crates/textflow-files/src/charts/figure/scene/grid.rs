use super::*;
fn paint(ty: &str, f: f64) -> String {
    let start = [239, 245, 250];
    let end = match (ty, f < 0.) {
        ("earth", false) => [147, 54, 27],
        ("earth", true) => [21, 102, 89],
        ("ink", false) => [26, 51, 77],
        ("ink", true) => [101, 69, 104],
        (_, false) => [12, 82, 157],
        (_, true) => [168, 63, 16],
    };
    let k = f.abs().clamp(0., 1.);
    let [r, g, b]: [u8; 3] =
        std::array::from_fn(|i| (start[i] as f64 * (1. - k) + end[i] as f64 * k).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}
pub(super) fn heat(c: &mut Canvas<'_>, data: &[Datum]) -> Result<()> {
    let columns = values(data, |d| &d.label);
    let rows = values(data, |d| &d.series);
    ensure!(
        columns.len() <= 28 && rows.len() <= 20,
        "请先筛选到 20 行和 28 列以内"
    );
    let correlation = c.spec.mode == "correlation";
    let standardized = c.spec.mode == "standardized";
    let peak = if correlation {
        1.
    } else {
        c.spec.heat_limit.unwrap_or_else(|| {
            data.iter()
                .filter_map(|d| d.y)
                .map(f64::abs)
                .fold(0., f64::max)
        })
    };
    let negative = correlation
        || c.spec.heat_signed
        || (c.spec.heat_limit.is_none() && data.iter().any(|d| d.y.is_some_and(|n| n < 0.)));
    ensure!(
        data.iter()
            .filter_map(|d| d.y)
            .all(|z| z.abs() <= peak && (negative || z >= 0.)),
        "图中数值超出保存的热图色阶"
    );
    let (left, top, width, height) = (
        232.,
        191.,
        908. / columns.len() as f64,
        442. / rows.len() as f64,
    );
    let _ = write!(
        c.svg,
        r##"<defs><pattern id="absent" patternUnits="userSpaceOnUse" width="8" height="8"><path d="M0 8L8 0" stroke="#c6d2e2" stroke-width="2"/></pattern></defs><rect x="{left}" y="{top}" width="908" height="442" fill="url(#absent)"/>"##
    );
    c.text(47., 161., 18, "start", &c.spec.y_caption, 10);
    for (i, s) in columns.iter().enumerate() {
        // Stagger dense columns so that four-digit years never collapse to
        // the same prefix. Keep full text in the SVG even for long labels.
        let x = left + width * (i as f64 + 0.5);
        let dense = width < 80.;
        let size = c.spec.publication.size(17).min(22);
        let y = if dense {
            if i % 2 == 0 { 149 } else { 175 }
        } else {
            166
        };
        let span = if dense { width * 2. - 5. } else { width - 5. };
        let glyph = if s.chars().all(|c| c.is_ascii_digit()) {
            0.66
        } else if s.is_ascii() {
            0.77
        } else {
            1.
        };
        let cap = (span / (glyph * f64::from(size))).floor().clamp(2., 14.) as usize;
        let title = escape(s);
        let visible = if s.chars().count() > cap {
            short(s, cap.saturating_sub(1))
        } else {
            title.clone()
        };
        let _ = write!(
            c.svg,
            r#"<text x="{x:.2}" y="{y}" font-size="{size}" text-anchor="middle"><title>{title}</title>{visible}</text>"#
        );
    }
    for (j, t) in rows.iter().enumerate() {
        c.text(
            left - 15.,
            top + height * (j as f64 + 0.5) + 6.,
            17,
            "end",
            t,
            11,
        );
    }
    let mut seen = BTreeSet::new();
    for d in data {
        let col = columns.binary_search(&d.label).unwrap_or_default();
        let row = rows.binary_search(&d.series).unwrap_or_default();
        ensure!(seen.insert((row, col)), "热图存在未汇总的重复坐标");
        let (x, y) = (left + col as f64 * width, top + row as f64 * height);
        let n = if correlation {
            let pairs = d.weight.context("缺少相关系数的配对数")?;
            ensure!(
                pairs >= 0.
                    && pairs.fract() == 0.
                    && pairs <= 9_007_199_254_740_991.
                    && (d.missing && d.y.is_none()
                        || pairs >= 2. && !d.missing && d.y.is_some_and(|n| n.abs() <= 1.)),
                "相关系数或配对数无效"
            );
            pairs as u64
        } else if standardized {
            let n = d.weight.context("缺少组内有效行数")?;
            ensure!(
                n >= 0.
                    && n.fract() == 0.
                    && n <= 9_007_199_254_740_991.
                    && (d.missing && d.y.is_none() || n > 0. && !d.missing && d.y.is_some()),
                "组内有效行数与换算值不符"
            );
            n as u64
        } else {
            d.n as u64
        };
        if let Some(z) = d.y.filter(|_| !d.missing) {
            let f = if peak > 0. { z / peak } else { 0. };
            let color = paint(&c.spec.palette, f);
            let unit = escape(&format!(
                "{} × {} · {} (n={})",
                d.series,
                d.label,
                num(z),
                n
            ));
            let _ = write!(
                c.svg,
                r##"<rect x="{x:.2}" y="{y:.2}" width="{width:.2}" height="{height:.2}" fill="{color}" stroke="white" stroke-width="2"><title>{unit}</title></rect>"##
            );
            let label = num(z);
            let text_size = c.spec.publication.size(16);
            if c.spec.labels
                && width > label.len() as f64 * f64::from(text_size) * 0.63 + 7.
                && height > f64::from(text_size) + 3.
            {
                let fill = if f.abs() > 0.66 { "white" } else { "#203346" };
                let _ = write!(
                    c.svg,
                    r#"<text x="{}" y="{}" font-size="{text_size}" text-anchor="middle" fill="{fill}">{label}</text>"#,
                    x + width / 2.,
                    y + height / 2. + 5.
                );
            }
        } else {
            let reason = if d.reason.is_empty() {
                "没有有效观测"
            } else {
                &d.reason
            };
            let unit = escape(&format!("{} × {} · {} (n={n})", d.series, d.label, reason));
            let _ = write!(
                c.svg,
                r#"<rect x="{x:.2}" y="{y:.2}" width="{width:.2}" height="{height:.2}" fill="transparent" stroke="white" stroke-width="2"><title>{unit}</title></rect>"#
            );
        }
        c.hit(d.row, x, y, width, height);
    }
    c.text(left, 655., 16, "start", &c.spec.x_caption, 16);
    if !c.spec.publication.show_legend {
        return Ok(());
    }
    let steps = if peak == 0. {
        vec![0.]
    } else if negative {
        vec![-1., -0.5, 0., 0.5, 1.]
    } else {
        vec![0., 0.25, 0.5, 0.75, 1.]
    };
    for (i, t) in steps.into_iter().enumerate() {
        let x = 542. + i as f64 * 104.;
        let fill = paint(&c.spec.palette, t);
        let _ = write!(
            c.svg,
            r#"<rect x="{x}" y="641" width="21" height="15" rx="2" fill="{fill}"/>"#
        );
        c.text(x + 26., 655., 15, "start", &num(peak * t), 10);
    }
    c.svg
        .push_str(r#"<rect x="1073" y="641" width="21" height="15" fill="url(#absent)"/>"#);
    c.text(1100., 655., 15, "start", "缺失", 3);
    Ok(())
}
