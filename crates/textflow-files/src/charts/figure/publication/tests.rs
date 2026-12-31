use super::*;
use crate::charts::{figure, png_workspace, png_workspace_for};
use serde_json::json;

fn words(style: &Publication) -> Result<Vec<Value>> {
    let spec = serde_json::to_string(style)?;
    Ok((0..160)
        .map(|i| {
            let word = match i % 4 {
                0 => format!("数据分析 {i}"),
                1 => format!("{i} 研究 & 复核"),
                2 => format!("term-{i} <other>"),
                _ => format!(
                    "{i} an-extremely-long-hyphenated-method-name-followed-by-other-subjects"
                ),
            };
            json!({"weight":1.+f64::from((160-i)/5),"term":word,"palette":"ocean",
            "view_title":"复核 & 研究分组","view_spec":spec})
        })
        .collect())
}

#[test]
fn bounds_reject_malformed_style_without_interpreting_markup() -> Result<()> {
    for c in [
        json!({"figure_width_mm":59}),
        json!({"figure_width_mm":211}),
        json!({"font_family":"SimSun\">"}),
        json!({"font_scale":0}),
        json!({"point_scale":151}),
        json!({"cloud_spacing":33}),
        json!({"cloud_seed":-1}),
        json!({"font_weight":"500px"}),
        json!({"line_style":"url(#pattern)"}),
        json!({"rank_values":"false"}),
        json!({"cloud_scale":"pow(2)"}),
    ] {
        assert!(Publication::from_config(&c).is_err(), "{c}");
    }
    assert_eq!(
        Publication::from_config(&json!({"view_limit":80}))?,
        Publication::default()
    );
    assert_eq!(png_workspace(320), png_workspace_for(320, 0));
    assert!(png_workspace_for(320, 85) < png_workspace(320));
    assert!(png_workspace_for(1200, 210) > png_workspace(1200));
    Ok(())
}

#[test]
fn the_page_sets_dpi_once_and_never_moves_hit_boxes() -> Result<()> {
    for (mm, dpi, width, height) in [
        (0, 320, 1800, 1110),
        (85, 320, 1071, 660),
        (170, 96, 643, 396),
        (60, 72, 170, 105),
        (210, 120, 992, 612),
    ] {
        let mut data = words(&Publication {
            figure_width_mm: mm,
            rank_ascending: true,
            rank_values: false,
            font_family: Family::Serif,
            font_scale: 115,
            show_brand: false,
            ..Default::default()
        })?;
        data.truncate(16);
        let (chart, hits) = figure::term_chart("term_ranking", &data)?;
        assert_eq!(hits.len(), 16);
        assert_eq!(hits[0].row, 11);
        assert!(
            chart.svg.contains("SimSun")
                && chart.svg.contains("权重升序")
                && !chart.svg.contains("TextFlow Studio")
        );
        assert_eq!(chart.width_mm, mm);
        let mut png = Vec::new();
        crate::charts::render_png(&chart, &mut png, dpi)?;
        let dim = |bytes: &[u8]| {
            (
                u32::from_be_bytes(bytes[16..20].try_into().unwrap()),
                u32::from_be_bytes(bytes[20..24].try_into().unwrap()),
            )
        };
        assert_eq!(dim(&png), (width, height));
        let preview = figure::term_scene("term_ranking", &data)?;
        assert_eq!(dim(&preview.png), (1080, 666));
        let view = figure::screen("term_ranking", &data)?;
        assert_eq!((view.width, view.height), (1080, 666));
        let mut decoder = png::Decoder::new(std::io::Cursor::new(&preview.png)).read_info()?;
        let mut pixels = vec![0; decoder.output_buffer_size().unwrap()];
        decoder.next_frame(&mut pixels)?;
        assert_eq!(pixels.len(), view.rgba.len());
        assert!(pixels == view.rgba);
        assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        assert_eq!(view.marks.len(), hits.len());
        for (a, b) in view.marks.iter().zip(hits.iter()) {
            assert_eq!((a.x, a.y, a.w, a.h, a.row), (b.x, b.y, b.w, b.h, b.row));
        }
        for (a, b) in preview.marks.iter().zip(hits.iter()) {
            assert_eq!((a.x, a.y, a.w, a.h, a.row), (b.x, b.y, b.w, b.h, b.row));
        }
    }
    Ok(())
}

#[test]
fn cloud_keeps_full_labels_and_auditable_overflow_at_physical_widths() -> Result<()> {
    let mut previous = String::new();
    for (i, scale) in [
        Scaling::Balanced,
        Scaling::Linear,
        Scaling::Root,
        Scaling::Log,
    ]
    .into_iter()
    .enumerate()
    {
        let style = Publication {
            cloud_scale: scale,
            font_scale: 115,
            cloud_seed: 71,
            cloud_spacing: 16,
            font_family: if i % 2 == 0 {
                Family::Sans
            } else {
                Family::Serif
            },
            font_weight: Weight::Bold,
            ..Default::default()
        };
        let mut original = words(&style)?;
        let stats = figure::mark_term_layout("term_cloud", &mut original)?;
        let placed = stats.placed;
        assert_eq!(placed + stats.no_room + stats.unmeasured, original.len());
        assert!((4..160).contains(&placed));
        assert_eq!(
            original
                .iter()
                .filter(|r| r["layout_status"] == "已排入")
                .count(),
            placed
        );
        let (a, marks) = figure::term_chart("term_cloud", &original)?;
        let (again, _) = figure::term_chart("term_cloud", &words(&style)?)?;
        assert_eq!(a.svg, again.svg);
        assert_ne!(a.svg, previous);
        let (other, _) = figure::term_chart(
            "term_cloud",
            &words(&Publication {
                cloud_seed: 72,
                ..style.clone()
            })?,
        )?;
        assert_ne!(a.svg, other.svg);
        assert!(
            !a.svg.contains("<other>")
                && a.svg.contains("&amp;")
                && a.svg.contains("by-other-subjects")
        );
        previous = a.svg;
        let (_, wide) = figure::term_chart(
            "term_cloud",
            &words(&Publication {
                figure_width_mm: 210,
                ..style
            })?,
        )?;
        assert_eq!(marks.len(), wide.len());
        for (k, m) in marks.iter().enumerate() {
            assert_eq!(original[m.row]["layout_status"], "已排入");
            assert!(m.x >= 41.99 && m.y >= 127.99 && m.x + m.w <= 1158.01 && m.y + m.h <= 658.01);
            assert_eq!(
                (m.row, m.x, m.y, m.w, m.h),
                (wide[k].row, wide[k].x, wide[k].y, wide[k].w, wide[k].h)
            );
            for b in &marks[..k] {
                assert!(
                    m.x + m.w <= b.x || b.x + b.w <= m.x || m.y + m.h <= b.y || b.y + b.h <= m.y
                );
            }
        }
    }
    Ok(())
}

#[test]
fn filtered_clouds_preserve_rank_position_category_and_original_omissions() -> Result<()> {
    for grouped in [false, true] {
        let mut data = words(&Publication::default())?;
        if grouped {
            for (i, r) in data.iter_mut().enumerate() {
                let g = 1 + i % 3;
                r["term_group"] = format!("来源 {g}").into();
                r["group_order"] = g.into();
            }
        }
        let s = figure::mark_term_layout("term_cloud", &mut data)?;
        let (full, marks) = figure::term_chart("term_cloud", &data)?;
        assert!(s.no_room > 0 && s.placed > 5);
        let hidden = data
            .iter()
            .find(|r| r["layout_status"] != "已排入")
            .unwrap()
            .clone();
        let error = figure::term_chart("term_cloud", std::slice::from_ref(&hidden))
            .err()
            .unwrap();
        assert!(error.to_string().contains("没有排进"));
        // Order and hidden rows in the current table do not renumber marks.
        let select = [5, 2, 1];
        let mut subset = vec![hidden];
        subset.extend(select.map(|i| data[marks[i].row].clone()));
        let (filtered, replayed) = figure::term_chart("term_cloud", &subset)?;
        assert_eq!(replayed.len(), 3);
        for (m, id) in replayed.iter().zip(select.into_iter().rev()) {
            let old = &marks[id];
            assert_eq!(data[old.row], subset[m.row]);
            assert_eq!((m.x, m.y, m.w, m.h), (old.x, old.y, old.w, old.h));
            let fragment = format!(
                "<text x=\"{:.2}\"",
                serde_json::from_str::<Value>(data[old.row]["cloud_layout"].as_str().unwrap())?[1]
                    ["placed"]["x"]
                    .as_f64()
                    .unwrap()
            );
            let at = full.svg.find(&fragment).unwrap();
            let end = full.svg[at..].find("</text>").unwrap();
            assert!(filtered.svg.contains(&full.svg[at..at + end]));
        }
        let mut malformed = subset.clone();
        malformed[1]["cloud_layout"] = Value::Null;
        assert!(figure::term_chart("term_cloud", &malformed).is_err());
        malformed[1]["cloud_layout"] = subset[2]["cloud_layout"].clone();
        assert!(figure::term_chart("term_cloud", &malformed).is_err());
        let mut layout: Value = serde_json::from_str(subset[1]["cloud_layout"].as_str().unwrap())?;
        layout[1]["placed"]["bounds"]["w"] = 5000.into();
        malformed[1]["cloud_layout"] = layout.to_string().into();
        assert!(figure::term_chart("term_cloud", &malformed).is_err());
    }
    Ok(())
}
