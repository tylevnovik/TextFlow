use super::*;
use std::f64::consts::TAU;
/// Deterministic, small force layout. Never change the graph used by a
/// centrality, community or backbone calculation to improve the drawing.
fn layout(n: usize, links: &[(usize, usize)], s: &Spec) -> Vec<(f64, f64)> {
    let mut p = (0..n)
        .map(|i| {
            let angle = TAU * (i as f64 / n as f64 + (s.seed % 1000) as f64 / 1000.);
            (600. + angle.cos() * 413., 385. + angle.sin() * 211.)
        })
        .collect::<Vec<_>>();
    if s.mode == "circle" {
        return p;
    }
    if n == 1 {
        return vec![(600., 389.)];
    }
    for tick in 0..140 {
        let mut force = vec![(0_f64, 0_f64); n];
        for i in 0..n {
            for j in 0..i {
                let x = p[i].0 - p[j].0;
                let y = p[i].1 - p[j].1;
                let d = (x * x + y * y).max(0.25);
                let k = 3600. / d;
                force[i].0 += k * x;
                force[i].1 += k * y;
                force[j].0 -= k * x;
                force[j].1 -= k * y;
            }
        }
        for &(i, j) in links {
            let x = p[i].0 - p[j].0;
            let y = p[i].1 - p[j].1;
            let k = (x.hypot(y) - 130.).max(0.) * 0.0009;
            force[i].0 -= k * x;
            force[i].1 -= k * y;
            force[j].0 += k * x;
            force[j].1 += k * y;
        }
        let temp = 21. * (1. - tick as f64 / 141.);
        for (v, (dx, dy)) in p.iter_mut().zip(force) {
            let dx = dx + (600. - v.0) * 0.11;
            let dy = dy + (390. - v.1) * 0.21;
            let k = (temp / dx.hypot(dy).max(0.001)).min(0.85);
            v.0 = (v.0 + dx * k).clamp(94., 1106.);
            v.1 = (v.1 + dy * k).clamp(170., 590.);
        }
    }
    p
}
pub(super) fn network(c: &mut Canvas<'_>, data: &[Datum]) -> Result<()> {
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
    let mut edges = vec![];
    let mut degree = vec![0usize; names.len()];
    let mut peak = 0f64;
    for d in data {
        let i = names.binary_search(&d.label).unwrap_or_default();
        let j = names.binary_search(&d.series).unwrap_or_default();
        ensure!(d.y()? > 0., "网络边权应为正数");
        peak = peak.max(d.y()?);
        edges.push((i, j));
        degree[i] += 1;
        degree[j] += 1;
    }
    let pos = layout(names.len(), &edges, c.spec);
    let radius = |i: usize| 8. + (degree[i] as f64).sqrt() * 2.;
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
            let shift = if c.spec.directed && edges.contains(&(j, i)) {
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
    order.sort_by_key(|&i| std::cmp::Reverse(degree[i]));
    let mut labels: Vec<(f64, f64, f64)> = vec![];
    for &i in &order {
        let (x, y) = pos[i];
        let color = c.color(1);
        symbol(&mut c.svg, 0, x, y, radius(i), color, &escape(&names[i]));
        let w = names[i].chars().count().min(12) as f64 * 17. + 14.;
        for s in [1., -1.] {
            let x = x.clamp(45. + w / 2., 1155. - w / 2.);
            let ty = y + s * (radius(i) + 17.);
            if !(146.0..=647.0).contains(&ty)
                || labels
                    .iter()
                    .any(|(a, b, t)| (x - a).abs() < (w + t) / 2. && (ty - b).abs() < 23.)
            {
                continue;
            }
            let _ = write!(
                c.svg,
                r#"<rect x="{}" y="{}" width="{w}" height="23" rx="5" fill="white" fill-opacity=".88"/>"#,
                x - w / 2.,
                ty - 12.
            );
            c.text(x, ty + 5., 16, "middle", &names[i], 12);
            labels.push((x, ty, w));
            break;
        }
    }
    c.text(
        47.,
        651.,
        16,
        "start",
        &format!(
            "{}点 · {}边 · {} · 点大小按当前度数 · 已标注 {} 点",
            names.len(),
            data.len(),
            if c.spec.directed { "有向" } else { "无向" },
            labels.len()
        ),
        70,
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
