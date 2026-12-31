use super::*;
use anyhow::Result;
use std::fs;
use tempfile::tempdir;

#[test]
fn txt_units_round_trip_and_dont_leak_the_source_name() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("退款.txt");
    let input = "第一条\r\n第二条\r\n \t\r\n第三条\r\n第四条\r\n";
    fs::write(&path, input)?;
    let original = read(&path, 1)?;
    assert_eq!(original.fields, ["file_name", "raw_text"]);
    assert_eq!(original.rows[0][1], input);
    for (unit, sep, expected) in [
        (
            TextUnit::Line,
            None,
            vec!["第一条", "第二条", "第三条", "第四条"],
        ),
        (
            TextUnit::Paragraph,
            None,
            vec!["第一条\r\n第二条", "第三条\r\n第四条"],
        ),
        (
            TextUnit::Separator,
            Some(" \t"),
            vec!["第一条\r\n第二条", "第三条\r\n第四条"],
        ),
    ] {
        let mut r = FileReader::new(ReadOptions {
            text_unit: unit,
            text_separator: sep.map(str::to_owned),
            ..Default::default()
        });
        let sample = r.read(&path, 1)?;
        assert_eq!(sample.count, expected.len());
        assert_eq!(sample.rows[0][1], expected[0]);
        let mut copy = FileReader::new(serde_json::from_value(serde_json::to_value(&r.options)?)?);
        let mut entries = vec![];
        let count = copy.visit(&path, |t| {
            entries.extend(t.rows.iter().map(|r| r[1].as_str().unwrap().to_owned()));
            Ok(())
        })?;
        assert_eq!(count, expected.len());
        assert_eq!(entries, expected);
    }
    let mut explicit = FileReader::new(ReadOptions {
        filename_as_title: true,
        ..Default::default()
    });
    assert_eq!(explicit.read(&path, 1)?.fields, ["title", "raw_text"]);
    fs::write(&path, "字\n".repeat(1100))?;
    explicit.options.text_unit = TextUnit::Line;
    let mut chunks = vec![];
    assert_eq!(
        explicit.visit(&path, |t| {
            chunks.push(t.rows.len());
            Ok(())
        })?,
        1100
    );
    assert_eq!(chunks, [512, 512, 76]);
    explicit.options.text_unit = TextUnit::Separator;
    assert!(explicit.read(&path, 0).is_err());
    Ok(())
}

#[test]
fn json_paths_are_suggestions_until_selected_and_preserve_metadata() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("list.json");
    let content = json!({"data":{"items":[{"id":"001","text":"甲","tags":["x","y"]},{"id":"002","text":"乙"}]},"total":2,"a.b/~":[{"text":"丙"}]});
    fs::write(&path, content.to_string())?;
    let mut r = FileReader::default();
    assert_eq!(r.read(&path, 3)?.count, 1);
    assert_eq!(
        r.record_paths,
        vec![("data.items".into(), 2), ("/a.b~1~0".into(), 1)]
    );
    for access in ["data.items", "$.data.items", "/data/items"] {
        r.options.json_path = Some(access.into());
        let t = r.read(&path, 1)?;
        assert_eq!(t.count, 2);
        assert_eq!(t.record(&t.rows[0]), content["data"]["items"][0]);
        assert_eq!(r.visit(&path, |_| Ok(()))?, 2);
    }
    r.options.json_path = Some("/a.b~1~0".into());
    assert_eq!(r.read(&path, 1)?.rows[0][0], "丙");
    for bad in ["total", "data.missing"] {
        r.options.json_path = Some(bad.into());
        assert!(r.read(&path, 1).is_err());
        assert!(!r.record_paths.is_empty());
    }
    Ok(())
}

#[test]
fn excel_code_masks_are_scoped_to_numbers_and_have_an_auditable_override() -> Result<()> {
    use rust_xlsxwriter::{Format, Workbook};
    let dir = tempdir()?;
    let path = dir.path().join("survey.xlsx");
    let mut book = Workbook::new();
    book.add_worksheet().set_name("说明")?;
    let sheet = book.add_worksheet().set_name("问卷")?;
    let mask = Format::new().set_num_format("00000");
    sheet
        .write_string(1, 2, "编号")?
        .write_string(1, 3, "星级")?
        .write_string(1, 4, "日期")?;
    sheet
        .write_number_with_format(2, 2, 1., &mask)?
        .write_number(2, 3, 4.)?
        .write_number_with_format(2, 4, 45658., &Format::new().set_num_format("yyyy-mm-dd"))?;
    sheet
        .write_string(3, 2, "00001")?
        .write_number(4, 2, 1.)?
        .write_number_with_format(5, 2, 123456., &mask)?;
    book.save(&path)?;
    let mut r = FileReader::new(ReadOptions {
        worksheet: Some("问卷".into()),
        header_row: Some(2),
        ..Default::default()
    });
    let t = r.read(&path, 10)?;
    assert_eq!(
        t.rows[0],
        vec![json!("00001"), json!(4), json!("2025-01-01")]
    );
    assert_eq!(t.rows[1][0], "00001");
    assert_eq!(t.rows[2][0], 1);
    assert_eq!(t.rows[3][0], "123456");
    assert!(r.format_examples[0].contains("存储值 1"));
    assert!(r.format_examples[0].contains("00001"));
    r.options.raw_numbers = true;
    assert_eq!(r.read(&path, 1)?.rows[0][0], 1);
    r.options.code_widths.insert("编号".into(), 7);
    let mut preview = vec![];
    r.visit(&path, |t| {
        preview.extend(t.rows.clone());
        Ok(())
    })?;
    assert_eq!(
        preview[0],
        vec![json!("0000001"), json!(4), json!("2025-01-01")]
    );
    assert_eq!(preview[1][0], "00001");
    assert_eq!(preview[2][0], "0000001");
    r.options.code_widths.insert("未知".into(), 1);
    assert!(r.read(&path, 1).is_err());
    Ok(())
}

#[test]
fn unclosed_delimited_fields_report_the_record_start() -> Result<()> {
    let dir = tempdir()?;
    for (name, content, line) in [
        ("bad.csv", "id,text\n1,\"\n2,alpha\n3,beta\n".into(), 2),
        (
            "bad.tsv",
            format!(
                "id\ttext\r\n01\t\"one\r\ntwo\"\r\n\r\n02\t\"{}\r\n03\tnext",
                "a".repeat(65536)
            ),
            5,
        ),
        ("bad-header.csv", "id,\"text".into(), 1),
        ("escaped-eof.csv", "id,text\r01,\"said \"\"".into(), 2),
    ] {
        let path = dir.path().join(name);
        fs::write(&path, content)?;
        let expected = format!("第 {line} 行开始的记录有未闭合的双引号");
        let mut reader = FileReader::default();
        let preview = reader.read(&path, 1).unwrap_err();
        let full = reader
            .visit(&path, |_| {
                panic!("incomplete final batch must not be delivered")
            })
            .unwrap_err();
        assert!(format!("{preview:#}").contains(&expected), "{preview:#}");
        assert_eq!(format!("{preview:#}"), format!("{full:#}"));
    }
    Ok(())
}

#[test]
fn delimited_quote_escapes_and_crlf_survive_the_sample_boundary() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("sep.csv");
    let prefix = "sep=;\r\nid;text\r\n01;\"";
    for n in [65535, 65533] {
        let body = "a".repeat(n - prefix.len());
        fs::write(
            &path,
            format!("{prefix}{body}\"\"\r\nx;y\"\r\n02;literal\"quote\r\n03;\"last\""),
        )?;
        let mut reader = FileReader::default();
        let preview = reader.read(&path, 1)?;
        assert_eq!(reader.options.delimiter, Delimiter::Semicolon);
        assert_eq!(reader.options.header_row, Some(2));
        assert_eq!(preview.count, 3);
        let mut rows = vec![];
        assert_eq!(
            reader.visit(&path, |t| {
                rows.extend(t.rows.clone());
                Ok(())
            })?,
            3
        );
        assert_eq!(preview.rows[0], rows[0]);
        assert_eq!(
            rows,
            [
                vec![json!("01"), json!(format!("{body}\"\r\nx;y"))],
                vec![json!("02"), json!("literal\"quote")],
                vec![json!("03"), json!("last")],
            ]
        );
    }
    Ok(())
}

#[test]
fn delimited_reader_propagates_a_checkpoint_during_a_long_quoted_record() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempdir()?;
    let path = dir.path().join("long.csv");
    fs::write(&path, format!("id,text\n1,\"{}\"", "a".repeat(200000)))?;
    let mut reader = FileReader::new(ReadOptions {
        encoding: TextEncoding::Utf8,
        ..Default::default()
    });
    let checks = AtomicUsize::new(0);
    reader.set_checkpoint(move || {
        if checks.fetch_add(1, Ordering::Relaxed) == 10 {
            return Err(std::io::Error::from(std::io::ErrorKind::Interrupted).into());
        }
        Ok(())
    });
    let error = reader
        .visit(&path, |_| {
            panic!("interrupted record must not be delivered")
        })
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<std::io::Error>().unwrap().kind(),
        std::io::ErrorKind::Interrupted
    );
    Ok(())
}

#[test]
fn gb18030_and_quoted_csv_preview_replays_exactly() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("旧表.csv");
    let text = "编号;标题;正文\r\n0001;城市研究;\"有,逗号;和\r\n换行及\"\"引号\"\"\"\r\n0002;资料;扩展字𠀀";
    let (data, _, bad) = encoding_rs::GB18030.encode(text);
    assert!(!bad);
    fs::write(&file, data)?;
    let mut r = FileReader::default();
    let preview = r.read(&file, 1)?;
    assert_eq!(preview.count, 2);
    assert_eq!(
        preview.rows[0],
        vec!["0001", "城市研究", "有,逗号;和\r\n换行及\"引号\""]
    );
    assert_eq!(r.options.encoding, TextEncoding::Gb18030);
    assert_eq!(r.options.delimiter, Delimiter::Semicolon);
    let mut rows = Vec::new();
    let mut replay = FileReader::new(serde_json::from_value(serde_json::to_value(r.options)?)?);
    assert_eq!(
        replay.visit(&file, |t| {
            rows.extend(t.rows.clone());
            Ok(())
        })?,
        2
    );
    assert_eq!(preview.rows[0], rows[0]);
    assert_eq!(rows[1][2], "扩展字𠀀");
    replay.options.encoding = TextEncoding::Utf8;
    assert!(replay.read(&file, 3).is_err());
    Ok(())
}

#[test]
fn header_after_notes_and_explicit_delimiter_work_with_quoted_text() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("mixed.csv");
    fs::write(
        &file,
        "分隔说明\n记录号|标题|正文\nX|新能源|\"a|b\"\nY|科技|\"中,\n英\"",
    )?;
    let mut reader = FileReader::new(ReadOptions {
        header_row: Some(2),
        ..Default::default()
    });
    let table = reader.read(&file, 2)?;
    assert_eq!(reader.options.delimiter, Delimiter::Pipe);
    assert_eq!(table.rows[1][2], "中,\n英");
    reader.options.header_row = Some(0);
    assert!(reader.read(&file, 1).is_err());
    reader.options.header_row = Some(55);
    assert!(reader.read(&file, 1).is_err());
    fs::write(&file, "a;b,c\n1;2,3\n")?;
    reader.options.header_row = None;
    reader.options.delimiter = Delimiter::Semicolon;
    assert_eq!(reader.read(&file, 1)?.fields, ["a", "b,c"]);
    fs::write(&file, "sep=;\r\nid;text\r\n01;\"A;B\"")?;
    let mut r = FileReader::default();
    assert_eq!(r.read(&file, 1)?.rows[0][1], "A;B");
    assert_eq!(r.options.header_row, Some(2));
    Ok(())
}

#[test]
fn strict_streaming_decodes_both_utf16_orders_and_rejects_truncated_input() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("批次.csv");
    let text = "id\ttext\r\n0001\t城市🌐\n0002\t台北";
    for little in [true, false] {
        let data = std::iter::once(0xfeffu16)
            .chain(text.encode_utf16())
            .flat_map(|u| {
                if little {
                    u.to_le_bytes()
                } else {
                    u.to_be_bytes()
                }
            })
            .collect::<Vec<_>>();
        fs::write(&file, &data)?;
        let mut r = FileReader::default();
        assert_eq!(r.read(&file, 1)?.rows[0][1], "城市🌐");
        assert_eq!(r.options.delimiter, Delimiter::Tab);
        assert_eq!(
            r.options.encoding,
            if little {
                TextEncoding::Utf16Le
            } else {
                TextEncoding::Utf16Be
            }
        );
        fs::write(&file, &data[..data.len() - 1])?;
        assert!(r.read(&file, 1).is_err());
        fs::write(&file, &data[2..])?;
        assert!(read(&file, 1).is_err());
        assert_eq!(r.read(&file, 2)?.rows[1][1], "台北");
    }
    fs::write(&file, b"id,name\n01,\x81")?;
    assert!(read(&file, 3).is_err());
    Ok(())
}

#[test]
fn mixed_width_and_code_points_across_blocks_are_lossless() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("a.txt");
    let text = format!("{}{}", "a".repeat(65535), "科研🦋".repeat(34000));
    fs::write(&path, &text)?;
    let mut r = FileReader::default();
    assert_eq!(r.read(&path, 1)?.rows[0][1], text);
    assert_eq!(r.options.encoding, TextEncoding::Utf8);
    let (data, _, bad) = encoding_rs::GB18030.encode(&text);
    assert!(!bad);
    fs::write(&path, data)?;
    assert_eq!(read(&path, 1)?.rows[0][1], text);
    let (data, _, bad) = encoding_rs::BIG5.encode("資料處理");
    assert!(!bad);
    fs::write(&path, data)?;
    r.options.encoding = TextEncoding::Big5;
    assert_eq!(r.read(&path, 1)?.rows[0][1], "資料處理");
    r.options.encoding = TextEncoding::Windows1252;
    fs::write(&path, b"caf\xe9")?;
    assert_eq!(r.read(&path, 1)?.rows[0][1], "café");
    Ok(())
}

#[test]
fn choose_sheet_after_empty_cover_and_use_absolute_excel_header() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("合并.xlsx");
    let mut book = rust_xlsxwriter::Workbook::new();
    book.add_worksheet().set_name("说明")?;
    let sheet = book.add_worksheet().set_name("研究组")?;
    sheet
        .write_string(0, 0, "合并说明")?
        .write_string(3, 1, "标题")?
        .write_string(3, 2, "年度")?
        .write_string(4, 1, "机构合作")?
        .write_number(4, 2, 2026.)?;
    book.save(&path)?;
    let mut r = FileReader::default();
    assert!(r.read(&path, 5).is_err());
    assert_eq!(r.sheets, ["说明", "研究组"]);
    r.options.worksheet = Some("研究组".into());
    r.options.header_row = Some(4);
    let table = r.read(&path, 5)?;
    assert_eq!(table.count, 1);
    assert_eq!(
        table.record(&table.rows[0]),
        json!({"标题":"机构合作","年度":2026})
    );
    r.options.worksheet = Some("不存在".into());
    assert!(r.read(&path, 1).is_err());
    r.options.worksheet = Some("研究组".into());
    r.options.header_row = Some(1);
    assert!(r.read(&path, 1).is_err());
    Ok(())
}
#[test]
fn json_lines_keeps_late_columns_and_reports_the_physical_line() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("late.jsonl");
    let mut data = (0..1024)
        .map(|id| json!({"编号":id,"标题":"研究"}).to_string() + "\r\n")
        .collect::<String>();
    data.push_str("\n{\"编号\":1024,\"新列\":[\"机构\",true]}\n");
    let (bytes, _, bad) = encoding_rs::GB18030.encode(&data);
    assert!(!bad);
    fs::write(&path, bytes)?;
    let sample = read(&path, 2)?;
    assert_eq!(sample.count, 1025);
    assert_eq!(sample.rows.len(), 2);
    assert_eq!(sample.fields.last().unwrap(), "新列");
    assert!(sample.record(&sample.rows[1])["新列"].is_null());
    let mut sizes = vec![];
    let mut n = 0;
    visit(&path, |t| {
        assert_eq!(sample.fields, t.fields);
        sizes.push(t.rows.len());
        for row in &t.rows {
            let v = t.record(row);
            assert_eq!(v["编号"], n);
            if n == 1024 {
                assert_eq!(v["新列"], json!(["机构", true]));
                assert!(v["标题"].is_null());
            } else {
                assert_eq!(v["标题"], "研究")
            }
            n += 1
        }
        assert_eq!(n, t.count);
        Ok(())
    })?;
    assert_eq!(sizes, [512, 512, 1]);
    assert_eq!(n, 1025);
    for invalid in ["[]", "null", "{oops}"] {
        fs::write(&path, format!("{{\"id\":1}}\n\n{invalid}\n"))?;
        let error = read(&path, 1).err().unwrap();
        assert!(format!("{error:#}").contains("第 3 行"), "{error:#}");
    }
    Ok(())
}

#[test]
fn spreadsheet_and_json_use_the_same_ordered_batches() -> Result<()> {
    let dir = tempdir()?;
    let rows = dir.path().join("rows.json");
    let cols = dir.path().join("columns.json");
    let excel = dir.path().join("sheet.xlsx");
    let ids = (0..1050).collect::<Vec<_>>();
    fs::write(
        &rows,
        serde_json::to_vec(&ids.iter().map(|id| json!({"id":id})).collect::<Vec<_>>())?,
    )?;
    fs::write(&cols, serde_json::to_vec(&json!({"id":ids}))?)?;
    let mut book = rust_xlsxwriter::Workbook::new();
    let sheet = book.add_worksheet();
    sheet.write_string(0, 0, "id")?;
    for &id in &ids {
        sheet.write_number(id + 1, 0, id)?;
    }
    book.save(&excel)?;
    for path in [&rows, &cols, &excel] {
        let preview = read(path, 3)?;
        assert_eq!(preview.count, ids.len());
        assert_eq!(preview.rows.len(), 3);
        let mut sizes = vec![];
        let mut n = 0usize;
        assert_eq!(
            visit(path, |table| {
                sizes.push(table.rows.len());
                for row in &table.rows {
                    assert_eq!(row[0], n);
                    n += 1;
                }
                assert_eq!(table.count, n);
                Ok(())
            })?,
            n
        );
        assert_eq!(sizes, [512, 512, 26]);
        let mut seen = 0;
        assert!(
            visit(path, |t| {
                seen += t.rows.len();
                bail!("stopped")
            })
            .is_err()
        );
        assert_eq!(seen, 512);
    }
    Ok(())
}

#[test]
fn stored_copy_keeps_the_selected_txt_title() -> Result<()> {
    let dir = tempdir()?;
    let copy = dir.path().join("笔记-2.txt");
    fs::write(&copy, "第二份")?;
    let mut r = FileReader {
        text_title: Some("笔记".into()),
        ..Default::default()
    };
    assert_eq!(
        r.read(&copy, 1)?.rows[0],
        vec![json!("笔记"), json!("第二份")]
    );
    Ok(())
}
#[test]
fn partial_preview_checks_progress_even_after_sample_rows_are_full() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let dir = tempdir()?;
    for (name, src) in [
        (
            "data.csv",
            "id,text\n".to_owned() + &"1,内容\n".repeat(2400),
        ),
        ("items.jsonl", "{\"id\":1}\n".repeat(2400)),
        ("data.txt", "文档".repeat(430000)),
        (
            "items.json",
            serde_json::to_string(&vec![json!({"x":"y"}); 2500])?,
        ),
    ] {
        let path = dir.path().join(name);
        fs::write(&path, src)?;
        let mut reader = FileReader::new(ReadOptions {
            encoding: TextEncoding::Utf8,
            ..Default::default()
        });
        let counter = Arc::new(AtomicUsize::new(0));
        let c = counter.clone();
        reader.set_checkpoint(move || {
            ensure!(c.fetch_add(1, Ordering::SeqCst) < 2, "user stop");
            Ok(())
        });
        let err = reader.read(&path, 3).unwrap_err();
        assert!(format!("{err:#}").contains("user stop"), "{name}");
        assert_eq!(
            read(&path, 3)?.rows.len(),
            if name == "data.txt" { 1 } else { 3 }
        );
    }
    Ok(())
}
