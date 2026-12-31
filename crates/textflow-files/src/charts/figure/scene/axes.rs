use super::coordinates::{Coordinates, Scale};
use super::*;
fn tick(c: &mut Canvas<'_>, x: f64, y: f64, label: &str, anchor: &str) {
    // Numeric tick strings are generated locally and never ellipsized.
    let size = c
        .spec
        .publication
        .size(18)
        .min(150 / label.len().max(1) as u32);
    let _ = write!(
        c.svg,
        r#"<text x="{x:.2}" y="{y:.2}" font-size="{size}" text-anchor="{anchor}">{label}</text>"#
    );
}
fn axes(c: &mut Canvas<'_>, x: Option<Scale>, y: Scale, years: bool) -> Result<()> {
    let x_labels = x.map(|v| v.labels(years)).transpose()?;
    let y_labels = y.labels(false)?;
    let mut labels = BTreeSet::new();
    for (i, y_tick) in y_labels.iter().enumerate() {
        let t = i as f64 / 5.;
        let y_pos = BOTTOM - H * t;
        tick(c, LEFT - 17., y_pos + 6., y_tick, "end");
        if c.spec.grid {
            let _ = write!(
                c.svg,
                r##"<path d="M{LEFT} {y_pos:.1}H{RIGHT}" stroke="#dce4ed" stroke-width="1.4"/>"##
            );
        }
        if let (Some(x), Some(x_labels)) = (x, &x_labels) {
            let mut v = x.tick(t);
            if years {
                v = v.round()
            }
            let label = &x_labels[i];
            if labels.insert(label) {
                let xpos = x.x(v);
                tick(c, xpos, BOTTOM + 32., label, "middle");
                if c.spec.grid {
                    let _ = write!(
                        c.svg,
                        r##"<path d="M{xpos:.1} {TOP}V{BOTTOM}" stroke="#e3eaf2" stroke-dasharray="5 5"/>"##
                    );
                }
            }
        }
    }
    let _ = write!(
        c.svg,
        r##"<path d="M{LEFT} {TOP}V{BOTTOM}H{RIGHT}" fill="none" stroke="#748ba3" stroke-width="1.8"/>"##
    );
    if !y.log && y.lo < 0. && y.hi > 0. {
        let base = y.y(0.);
        let _ = write!(
            c.svg,
            r##"<path d="M{LEFT} {base}H{RIGHT}" stroke="#556b85" stroke-width="2"/>"##
        );
    }
    let label = |s: &str, log: bool| {
        if log {
            format!("{s} (log₁₀)")
        } else {
            s.to_owned()
        }
    };
    let y_label = label(&c.spec.y_caption, c.spec.y_log);
    let size = c.spec.publication.size(18);
    let x_label = label(&c.spec.x_caption, c.spec.x_log);
    c.text((LEFT + RIGHT) / 2., 648., 19, "middle", &x_label, 40);
    let _ = write!(
        c.svg,
        r#"<text transform="translate(26 390) rotate(-90)" font-size="{size}" text-anchor="middle">{}</text>"#,
        short(&y_label, c.spec.publication.cap(18))
    );
    Ok(())
}
fn series(data: &[Datum]) -> Result<(Vec<String>, Vec<usize>)> {
    let names = values(data, |d| &d.series);
    ensure!(names.len() <= 8, "请先筛选至 8 个系列以内");
    let mut slots = (0..names.len()).collect::<Vec<_>>();
    for d in data {
        if let Some(n) = d.slot {
            slots[names.binary_search(&d.series).unwrap()] = n;
        }
    }
    Ok((names, slots))
}
pub(super) fn points(c: &mut Canvas<'_>, kind: Family, data: &[Datum]) -> Result<()> {
    let scatter = kind == Family::Scatter;
    let (groups, slots) = series(data)?;
    let curve = c.spec.key == "curve_plot";
    let range = Coordinates::resolve(c.spec, kind, data)?;
    let x = range.x.context("缺少横轴范围")?;
    let y = range.y;
    let stacked = !scatter && c.spec.mode == "stacked";
    c.legend(&groups, &slots);
    axes(
        c,
        Some(x),
        y,
        !curve && !scatter && c.spec.mode != "ordered",
    )?;
    if curve && c.spec.mode == "roc" {
        let _ = write!(
            c.svg,
            r##"<path d="M{LEFT} {BOTTOM}L{RIGHT} {TOP}" stroke="#627790" stroke-width="2" stroke-dasharray="9 8"/>"##
        );
    }
    let maximum = range.size_max.max(f64::MIN_POSITIVE);
    let mut placed = Vec::<(f64, f64, f64)>::new();
    for (&group, tag) in slots.iter().zip(&groups) {
        let color = c.color(group);
        let dash = c.spec.publication.dash(group);
        let mut points = data.iter().filter(|p| p.series == *tag).collect::<Vec<_>>();
        if !scatter {
            points.sort_by(|a, b| a.compare(b, curve));
            if curve
                && c.spec.mode == "pr"
                && let Some(first) = points.first()
                && first.order.unwrap_or_default() == 0
            {
                let (x1, y1) = (x.x(first.x()?), y.y(first.y()?));
                let _ = write!(
                    c.svg,
                    r#"<path d="M{LEFT} {y1}H{x1}" stroke="{color}" stroke-width="3.5"{dash}/>"#
                );
            }
            for pair in points.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                // Filtering points can remove segments but must not invent
                // a new line that cuts across the removed observations.
                if let (Some(left), Some(right)) = (a.order, b.order)
                    && right != left + 1
                {
                    continue;
                }
                if c.spec.mode != "ordered"
                    && matches!(c.spec.gap.as_str(), "break" | "observed_zero")
                    && b.x()? - a.x()? > 1.
                {
                    continue;
                }
                let (Some(ya), Some(yb)) = (a.y, b.y) else {
                    continue;
                };
                let (x1, x2, y1, y2) = (x.x(a.x()?), x.x(b.x()?), y.y(ya), y.y(yb));
                if stacked {
                    let l1 = y.y(a.lo.context("堆积图缺少基线")?);
                    let l2 = y.y(b.lo.context("堆积图缺少基线")?);
                    let _ = write!(
                        c.svg,
                        r#"<path d="M{x1} {l1}V{y1} L{x2} {y2} V{l2}Z" fill="{color}" opacity=".68"/>"#
                    );
                }
                if curve && c.spec.mode == "pr" {
                    let _ = write!(
                        c.svg,
                        r#"<path d="M{x1:.2} {y1:.2}V{y2:.2}H{x2:.2}" stroke="{color}" stroke-width="3.5"{dash}/>"#
                    );
                    continue;
                }
                let _ = write!(
                    c.svg,
                    r#"<path d="M{x1:.2} {y1:.2}L{x2:.2} {y2:.2}" stroke="{color}" stroke-width="3.5"{dash}/>"#
                );
            }
        }
        for d in points {
            let Some(v) = d.y else { continue };
            let (px, py) = (x.x(d.x()?), y.y(v));
            let radius = d
                .weight
                .filter(|_| scatter)
                .map_or(if scatter { 6. } else { 7. }, |w| {
                    4. + 10. * (w.max(0.) / maximum).sqrt()
                });
            let radius = radius * f64::from(c.spec.publication.point_scale) / 100.;
            let title = escape(&format!(
                "{} {} · {} / {}",
                tag,
                d.label,
                num(d.x()?),
                num(if stacked { d.weight.unwrap_or(v) } else { v })
            ));
            if d.missing && kind == Family::Trend && !curve {
                let reason = escape(&d.reason);
                let r = if stacked { radius * 0.74 } else { radius };
                let _ = write!(
                    c.svg,
                    r#"<circle cx="{px:.2}" cy="{py:.2}" r="{r:.2}" fill="white" stroke="{color}" stroke-width="2.5"><title>{title} · 补零 · {reason}</title></circle>"#
                );
            } else {
                symbol(&mut c.svg, group, px, py, radius, color, &title);
            }
            let t = radius.max(10.);
            c.hit(d.row, px - t, py - t, 2. * t, 2. * t);
            if c.spec.labels && placed.len() < 30 {
                let label = if scatter {
                    d.label.clone()
                } else {
                    num(if stacked { d.weight.unwrap_or(v) } else { v })
                };
                let cap = if scatter { 10 } else { 8 };
                let width = label.chars().count().min(cap) as f64 * 16. + 5.;
                let centre = px.clamp(LEFT + width / 2., RIGHT - width / 2.);
                let top = py - radius - 9.;
                if !label.is_empty()
                    && top > TOP - 7.
                    && !placed.iter().any(|(x, y, w)| {
                        (x - centre).abs() < (w + width) * 0.5 && (top - y).abs() < 21.
                    })
                {
                    c.text(centre, top, 16, "middle", &label, cap);
                    placed.push((centre, top, width));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn bars(c: &mut Canvas<'_>, kind: Family, data: &[Datum]) -> Result<()> {
    let boxes = kind == Family::Distribution && c.spec.mode == "box";
    let histogram = kind == Family::Distribution && !boxes;
    let (groups, slots) = series(data)?;
    let range = Coordinates::resolve(c.spec, kind, data)?;
    let stacked = c.spec.mode == "stacked";
    let mut labels = BTreeMap::<usize, String>::new();
    for (i, d) in data.iter().enumerate() {
        let j = if boxes {
            d.slot.unwrap_or(i)
        } else {
            d.x()? as usize
        };
        let text = if histogram {
            num((d.lo.context("缺少分箱下界")? + d.hi.context("缺少分箱上界")?) * 0.5)
        } else {
            d.label.clone()
        };
        labels.entry(j).or_insert(text);
    }
    let y = range.y;
    if !boxes {
        c.legend(&groups, &slots);
    }
    axes(c, None, y, false)?;
    let width = W / range.categories as f64;
    let slot = if stacked || boxes {
        width
    } else {
        width / range.series as f64
    };
    let bar = (slot * if histogram { 0.94 } else { 0.72 }).min(100.);
    let label_step = range.categories.div_ceil(if histogram { 9 } else { 15 });
    for (&i, label) in &labels {
        if i % label_step == 0 {
            let cap = ((width * label_step as f64 - 6.) / 16.)
                .floor()
                .clamp(2., 12.) as usize;
            c.text(
                LEFT + width * (i as f64 + 0.5),
                606.,
                16,
                "middle",
                label,
                if histogram { 12 } else { cap },
            );
        }
    }
    for (i, d) in data.iter().enumerate() {
        let j = if boxes {
            d.slot.unwrap_or(i)
        } else {
            d.x()? as usize
        };
        let group = slots[groups.binary_search(&d.series).unwrap_or(0)];
        let color = c.color(if boxes { j } else { group });
        let centre = LEFT
            + j as f64 * width
            + slot
                * (if stacked || boxes {
                    0.5
                } else {
                    group as f64 + 0.5
                });
        let v = d.y()?;
        let name = escape(&format!(
            "{} {} · {} (n={})",
            d.label,
            d.series,
            num(if stacked { d.weight.unwrap_or(v) } else { v }),
            d.n
        ));
        let _ = write!(c.svg, "<g><title>{name}</title>");
        if boxes {
            let (min, lo, hi, max) = (
                d.x()?,
                d.lo.context("缺少第一四分位数")?,
                d.hi.context("缺少第三四分位数")?,
                d.raw.context("缺少上须")?,
            );
            ensure!(
                min <= lo && lo <= v && v <= hi && hi <= max,
                "箱线图的分位次序无效"
            );
            let (y1, y2, med, y3, y4) = (y.y(max), y.y(hi), y.y(v), y.y(lo), y.y(min));
            let (left, cap, delta) = (centre - bar / 2., centre - bar / 4., bar / 2.);
            let size = (y3 - y2).max(1.);
            let _ = write!(
                c.svg,
                r##"<path d="M{centre} {y1}V{y4} M{cap} {y1}h{delta} M{cap} {y4}h{delta}" stroke="{color}" stroke-width="3"/><rect x="{left}" y="{y2}" width="{bar}" height="{size}" fill="{color}" fill-opacity=".19" stroke="{color}" stroke-width="2.5" rx="3"/><path d="M{left} {med}h{bar}" stroke="#172f49" stroke-width="4"/>"##
            );
            let out = d.weight.unwrap_or_default() as usize;
            if slot >= 140. || (slot >= 74. && (c.spec.labels || out > 0)) {
                c.text(
                    centre,
                    TOP - 16.,
                    16,
                    "middle",
                    &if slot >= 140. {
                        format!("n={} · 离群 {out}", d.n)
                    } else {
                        format!("n={}", d.n)
                    },
                    14,
                );
            }
            c.hit(d.row, left, y1 - 5., bar, y4 - y1 + 10.);
        } else {
            let baseline = if stacked {
                d.lo.context("堆积图缺少基线")?
            } else {
                0.
            };
            let (a, b) = (y.y(v), y.y(baseline));
            let (left, top, size) = (centre - bar * 0.5, a.min(b), (b - a).abs().max(1.));
            let _ = write!(
                c.svg,
                r#"<rect x="{left}" y="{top}" width="{bar}" height="{size}" fill="{color}" rx="2"/>"#
            );
            if !stacked
                && !histogram
                && let (Some(lo), Some(hi)) = (d.lo, d.hi)
            {
                let (yt, yb) = (y.y(hi), y.y(lo));
                let half = (bar * 0.4).min(11.);
                let cap = centre - half;
                let span = half * 2.;
                let _ = write!(
                    c.svg,
                    r##"<path d="M{centre} {yt}V{yb} M{cap} {yt}h{span} M{cap} {yb}h{span}" stroke="#18283a" stroke-width="2.8" fill="none"/>"##
                );
            }
            if c.spec.labels && slot > 48. && (!stacked || size > 25.) {
                let txt = num(if stacked { d.weight.unwrap_or(v) } else { v });
                let ty = if stacked {
                    top + size / 2. + 6.
                } else if v >= 0. {
                    a - 8.
                } else {
                    a + 18.
                };
                if stacked {
                    let text_size = c.spec.publication.size(15);
                    let _ = write!(
                        c.svg,
                        r#"<text x="{centre}" y="{ty}" font-size="{text_size}" text-anchor="middle" fill="white">{txt}</text>"#
                    );
                } else {
                    c.text(centre, ty, 15, "middle", &txt, 10);
                }
            }
            let hit = size.max(10.);
            c.hit(d.row, left, top + (size - hit) * 0.5, bar, hit);
        }
        c.svg.push_str("</g>");
    }
    Ok(())
}
