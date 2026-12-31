use super::*;
pub(super) fn network(c: &mut Canvas<'_>, data: &[Datum], rows: &[Value]) -> Result<()> {
    let names = data
        .iter()
        .flat_map(|d| [&d.label, &d.series])
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    ensure!(
        names.len() <= 36 && data.len() <= 128,
        "请先将显示范围限制到 36 点、128 边以内"
    );
    let scale = c.spec.network_scale.as_ref().context("图中没有顶点范围")?;
    let peak = scale.edge_peak;
    let mut edges = Vec::new();
    let mut vertices = BTreeMap::new();
    let mut classes = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for d in data {
        let i = names.binary_search(&d.label).unwrap();
        let j = names.binary_search(&d.series).unwrap();
        ensure!(
            d.y()? > 0. && d.y()? <= peak && seen.insert((i, j)),
            "图中有重复边或边权超出原图"
        );
        edges.push((i, j));
        for (id, side) in [(i, "source"), (j, "target")] {
            let v = network::Vertex::read(&rows[d.row], side, scale)?;
            if v.class > 0 {
                ensure!(
                    classes
                        .insert(v.class, v.group.clone())
                        .is_none_or(|s| s == v.group),
                    "同一分类编号出现多种组名"
                );
            }
            ensure!(
                vertices
                    .insert(id, v.clone())
                    .is_none_or(|previous| previous == v),
                "同一顶点「{}」的位置或属性不一致",
                names[id]
            );
        }
    }
    ensure!(
        classes.values().collect::<BTreeSet<_>>().len() == classes.len(),
        "同一组名被指定到不同类别"
    );
    if c.spec.publication.show_legend && !classes.is_empty() {
        let span = 1080. / classes.len() as f64;
        for (i, (&key, name)) in classes.iter().enumerate() {
            let x = 60. + i as f64 * span;
            let color = c.color(key - 1);
            symbol(&mut c.svg, 0, x, 151., 8., color, &escape(name));
            c.text(
                x + 16.,
                157.,
                16,
                "start",
                &format!("{key} · {name}"),
                ((span - 32.) / 16.).floor().clamp(6., 20.) as usize,
            );
        }
    }
    let nodes = vertices.into_values().collect::<Vec<_>>();
    let pos = nodes.iter().map(network::Vertex::at).collect::<Vec<_>>();
    let radius = |i: usize| nodes[i].radius(scale);
    for (d, &(i, j)) in data.iter().zip(&edges) {
        let (x, y) = pos[i];
        let (u, v) = pos[j];
        let ratio = (d.y()? / peak).sqrt();
        let color = c.color(0);
        let title = escape(&format!(
            "{} {} {} · {}",
            d.label,
            if c.spec.directed { "→" } else { "—" },
            d.series,
            num(d.y()?)
        ));
        let _ = write!(c.svg, "<g><title>{title}</title>");
        let w = 1.3 + ratio * 6.2;
        let (mx, my) = if i == j {
            let _ = write!(
                c.svg,
                r#"<path d="M{x} {y} c-55 -55 55 -55 0 0" fill="none" stroke="{color}" stroke-width="{w}" opacity=".72"/>"#
            );
            (x, y - 41.)
        } else {
            let dist = (u - x).hypot(v - y).max(0.01);
            let (a, b) = ((u - x) / dist, (v - y) / dist);
            let shift = if c.spec.directed && rows[d.row]["reciprocal"] == true {
                11.
            } else {
                0.
            };
            let (mx, my) = ((x + u) / 2. - shift * b, (y + v) / 2. + shift * a);
            let dir = (u - mx).hypot(v - my).max(0.01);
            let (dx, dy) = ((u - mx) / dir, (v - my) / dir);
            let (xx, yy) = (u - dx * (radius(j) + 2.), v - dy * (radius(j) + 2.));
            let _ = write!(
                c.svg,
                r#"<path d="M{x} {y}L{mx} {my}L{xx} {yy}" stroke="{color}" fill="none" stroke-width="{w:.2}" stroke-linecap="round" opacity=".53"/>"#
            );
            if c.spec.directed {
                let _ = write!(
                    c.svg,
                    r#"<path d="M{xx} {yy}l{} {}l{} {}Z" fill="{color}"/>"#,
                    -15. * dx - 6. * dy,
                    -15. * dy + 6. * dx,
                    12. * dy,
                    -12. * dx
                );
            }
            (mx, my)
        };
        symbol(&mut c.svg, 0, mx, my, 4.8, color, &title);
        if c.spec.labels && data.len() <= 14 {
            c.text(mx, my - 9., 16, "middle", &num(d.y()?), 9);
        }
        c.hit(d.row, mx - 12., my - 12., 24., 24.);
        c.svg.push_str("</g>");
    }
    let mut order = (0..names.len()).collect::<Vec<_>>();
    order.sort_by(|&i, &j| {
        nodes[j]
            .size
            .total_cmp(&nodes[i].size)
            .then(nodes[j].degree.cmp(&nodes[i].degree))
    });
    let mut labels: Vec<(f64, f64, f64)> = vec![];
    for &i in &order {
        let (x, y) = pos[i];
        let v = &nodes[i];
        let color = c.color(v.class.checked_sub(1).unwrap_or(1));
        let unit = if scale.size_field.is_empty() {
            "制图时度数"
        } else {
            &scale.size_field
        };
        let name = if v.class == 0 {
            names[i].clone()
        } else {
            format!("{} · {}", names[i], v.group)
        };
        let title = escape(&format!("{name} · {unit} {}", num(v.size)));
        symbol(&mut c.svg, 0, x, y, radius(i), color, &title);
        if v.class > 0 {
            let _ = write!(
                c.svg,
                r#"<text x="{x}" y="{}" fill="white" text-anchor="middle" font-size="13">{}</text>"#,
                y + 4.5,
                v.class
            );
        }
        let text_size = f64::from(c.spec.publication.size(16));
        let cap = c.spec.publication.cap(13);
        let w = names[i]
            .chars()
            .take(cap + 1)
            .map(|v| if v.is_ascii() { 0.7 } else { 1. })
            .sum::<f64>()
            * text_size
            + 16.;
        let h = text_size + 6.;
        let distance = radius(i) + h / 2. + 4.;
        let side = radius(i) + w / 2. + 5.;
        for (tx, ty) in [
            (x, y + distance),
            (x, y - distance),
            (x + side, y),
            (x - side, y),
        ] {
            let x = tx.clamp(43. + w / 2., 1157. - w / 2.);
            if ty + h / 2. > 625.
                || ty - h / 2.
                    < if classes.is_empty() || !c.spec.publication.show_legend {
                        132.
                    } else {
                        165.
                    }
                || labels
                    .iter()
                    .any(|(a, b, t)| (x - a).abs() < (w + t) / 2. + 3. && (ty - b).abs() < h + 3.)
                || pos.iter().enumerate().any(|(j, &(a, b))| {
                    (x - a).abs() < w / 2. + radius(j) + 1.
                        && (ty - b).abs() < h / 2. + radius(j) + 1.
                })
                || c.marks.iter().any(|m| {
                    (x - f64::from(m.x + m.w / 2.)).abs() < w / 2. + 7.
                        && (ty - f64::from(m.y + m.h / 2.)).abs() < h / 2. + 7.
                })
            {
                continue;
            }
            let _ = write!(
                c.svg,
                r#"<rect x="{}" y="{}" width="{w}" height="{h}" rx="5" fill="white" fill-opacity=".88"/>"#,
                x - w / 2.,
                ty - h / 2.
            );
            c.text(x, ty + text_size * 0.32, 16, "middle", &names[i], 13);
            labels.push((x, ty, w));
            break;
        }
    }
    let unit = if scale.size_field.is_empty() {
        "制图时度数"
    } else {
        &scale.size_field
    };
    let method = match c.spec.mode.as_str() {
        "fixed" => "指定坐标",
        "force" => "力导向",
        _ => "环形",
    };
    c.text(
        47.,
        651.,
        16,
        "start",
        &format!(
            "{} 点 · {} 边 · {} · {method} · 已标注 {} 点 · 大小按 {unit}",
            names.len(),
            data.len(),
            if c.spec.directed { "有向" } else { "无向" },
            labels.len()
        ),
        65,
    );
    Ok(())
}
pub(super) fn flow(c: &mut Canvas<'_>, data: &[Datum]) -> Result<()> {
    let left = values(data, |d| &d.label);
    let right = values(data, |d| &d.series);
    ensure!(
        left.len().max(right.len()) <= 12 && data.len() <= 96,
        "两侧最多各 12 项，最多 96 条流向"
    );
    let mut all = 0.;
    for d in data {
        ensure!(d.y()? > 0., "流量必须为正数");
        all += d.y()?;
    }
    let scale = (446. - 14. * (left.len().max(right.len()) as f64 - 1.)) / all;
    ensure!(scale.is_finite(), "流量量级超出绘图范围");
    let mut sides = [BTreeMap::new(), BTreeMap::new()];
    for (j, names) in [&left, &right].into_iter().enumerate() {
        let mut y = 399. - (scale * all + 14. * (names.len() as f64 - 1.)) / 2.;
        let x = if j == 0 { 247. } else { 934. };
        let title = if j == 0 {
            &c.spec.x_caption
        } else {
            &c.spec.y_caption
        };
        c.text(x + 9., 155., 20, "middle", title, 20);
        for (i, name) in names.iter().enumerate() {
            let n = data
                .iter()
                .filter(|d| {
                    if j == 0 {
                        d.label == *name
                    } else {
                        d.series == *name
                    }
                })
                .filter_map(|d| d.y)
                .sum::<f64>();
            let h = scale * n;
            let color = c.color(i);
            let _ = write!(
                c.svg,
                r#"<rect x="{x}" y="{y}" width="18" height="{h}" fill="{color}" rx="2"/>"#
            );
            let label = if c.spec.labels {
                format!("{name} · {}", num(n))
            } else {
                name.clone()
            };
            c.text(
                if j == 0 { 235. } else { 962. },
                y + h * 0.5 + 5.,
                16,
                if j == 0 { "end" } else { "start" },
                &label,
                13,
            );
            sides[j].insert(name, y);
            y += h + 14.;
        }
    }
    for d in data {
        let a = sides[0][&d.label];
        let b = sides[1][&d.series];
        let h = d.y()? * scale;
        let color = c.color(left.binary_search(&d.label).unwrap_or_default());
        let title = escape(&format!("{} → {} · {}", d.label, d.series, num(d.y()?)));
        let _ = write!(
            c.svg,
            r#"<path d="M265 {a}C598 {a} 602 {b} 934 {b}v{h}C602 {} 598 {} 265 {}Z" fill="{color}" opacity=".46"><title>{title}</title></path>"#,
            b + h,
            a + h,
            a + h
        );
        let y = a + h * 0.5;
        symbol(&mut c.svg, 0, 276., y, 4., color, &title);
        c.hit(d.row, 265., y - h.max(6.) * 0.5, 54., h.max(6.));
        sides[0].insert(&d.label, a + h);
        sides[1].insert(&d.series, b + h);
    }
    c.text(
        600.,
        650.,
        17,
        "middle",
        &format!("转移总量 {} · 两侧仅统计有明确起点和终点的记录", num(all)),
        54,
    );
    Ok(())
}
