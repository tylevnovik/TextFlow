//! A table can lend its primitive cells directly to tabular writers. The JSON
//! serializer still owns the schema, history, digest and preview of each table.
use super::*;
use std::{ops::Range, sync::Arc};

/// A borrowed UTF-8 cell or a JSON scalar. Large fixed-schema tables never
/// clone the strings into an intermediate row object.
pub enum Cell<'a> {
    Text(&'a str),
    Json(Cow<'a, Value>),
}
impl Cell<'_> {
    pub fn number(v: impl Into<Value>) -> Self {
        Self::Json(Cow::Owned(v.into()))
    }
    pub(super) fn csv<'b>(&'b self, buffer: &'b mut Vec<u8>) -> Result<Cow<'b, [u8]>> {
        let value = match self {
            Cell::Text(s) => *s,
            Cell::Json(v) => match v.as_ref() {
                Value::String(s) => s,
                Value::Null => return Ok(Cow::Borrowed(b"")),
                other => {
                    buffer.clear();
                    serde_json::to_writer(&mut *buffer, other)?;
                    return Ok(Cow::Borrowed(buffer));
                }
            },
        };
        Ok(match safe_text(value) {
            Cow::Borrowed(s) => Cow::Borrowed(s.as_bytes()),
            Cow::Owned(s) => Cow::Owned(s.into_bytes()),
        })
    }
}

type Emit<'b> = dyn FnMut(&[Cell<'_>]) -> Result<()> + 'b;
type Direct<'a> = dyn Fn(Range<usize>, &mut Emit<'_>) -> Result<()> + Send + Sync + 'a;
type Indexed<'a> =
    dyn Fn(Range<usize>, Option<&[Option<usize>]>, &mut Emit<'_>) -> Result<()> + Send + Sync + 'a;

#[derive(Clone)]
pub(super) enum Scan<'a> {
    Fixed(Vec<String>, Arc<Direct<'a>>),
    Indexed(Vec<String>, Arc<Indexed<'a>>),
}

impl<'a> Sheet<'a> {
    /// Borrow a rectangular, immutable set of cells in the given column order.
    /// Lets archived data stay dictionary encoded across CSV and Excel writes.
    /// A row object is only required for a chart, JSON stream or preview.
    pub fn indexed(
        key: &'a str,
        label: &'a str,
        fields: Vec<String>,
        count: usize,
        cell: impl Fn(usize, usize) -> &'a Value + Copy + Send + Sync + 'a,
    ) -> Result<Self> {
        let n = fields.len();
        ensure!(
            n > 0 && fields.iter().collect::<HashSet<_>>().len() == n,
            "表格需要非重复的列名"
        );
        let schema = fields.clone();
        let row = Arc::new(move |i| {
            Ok(Cow::Owned(Value::Object(
                schema
                    .iter()
                    .enumerate()
                    .map(|(j, k)| (k.clone(), cell(i, j).clone()))
                    .collect(),
            )))
        }) as Arc<Fetch<'a>>;
        let read = row.clone();
        let stream = Arc::new(move |out: &mut dyn Write| -> Result<()> {
            let mut buf = BufWriter::with_capacity(65536, out);
            buf.write_all(b"[")?;
            for i in 0..count {
                if i > 0 {
                    buf.write_all(b",")?;
                }
                serde_json::to_writer(&mut buf, &read(i)?)?;
            }
            buf.write_all(b"]")?;
            buf.flush()?;
            Ok(())
        });
        let scan = Arc::new(
            move |range: Range<usize>,
                  projection: Option<&[Option<usize>]>,
                  emit: &mut Emit<'_>| {
                let mut cells = Vec::with_capacity(projection.map_or(n, <[_]>::len));
                for i in range {
                    cells.clear();
                    if let Some(columns) = projection {
                        cells.extend(columns.iter().map(|j| {
                            Cell::Json(Cow::Borrowed(j.map_or(&Value::Null, |j| cell(i, j))))
                        }));
                    } else {
                        cells.extend((0..n).map(|j| Cell::Json(Cow::Borrowed(cell(i, j)))));
                    }
                    emit(&cells)?;
                }
                Ok(())
            },
        );
        Ok(Self {
            key,
            label,
            count,
            chart_rows: 0..count,
            scan: Some(Scan::Indexed(fields.clone(), scan)),
            measures: crate::metrics::known(key, &fields).into(),
            fields,
            check: None,
            digest: Default::default(),
            row,
            stream,
        })
    }

    /// Reserve this path for fixed-schema structs. Validate both field order
    /// and the first row against serde before attaching the borrowed scanner.
    pub fn flat<T, F, const N: usize>(
        key: &'a str,
        label: &'a str,
        records: &'a [T],
        names: [&'static str; N],
        cells: F,
    ) -> Result<Self>
    where
        T: Serialize + Sync,
        F: Fn(&T) -> [Cell<'_>; N] + Send + Sync + 'a,
    {
        let mut table = Self::typed(key, label, records)?;
        let Some(first) = records.first() else {
            return Ok(table);
        };
        let reference = table.row(0)?;
        if table.fields != names
            || cells(first).iter().zip(names).any(|(v, field)| {
                let value = &reference[field];
                match v {
                    Cell::Text(text) => Some(*text) != value.as_str(),
                    Cell::Json(cell) => cell.as_ref() != value,
                }
            })
        {
            return Ok(table);
        }
        table.scan = Some(Scan::Fixed(
            table.fields.clone(),
            Arc::new(move |range, emit| {
                for row in &records[range] {
                    emit(&cells(row))?;
                }
                Ok(())
            }),
        ));
        Ok(table)
    }

    pub(super) fn scanner(&self) -> Option<&Scan<'a>> {
        self.scan.as_ref().filter(|s| match s {
            Scan::Fixed(schema, _) => schema == &self.fields,
            Scan::Indexed(..) => true,
        })
    }

    pub(super) fn visit(
        &self,
        range: Range<usize>,
        mut emit: impl FnMut(&[Cell<'_>]) -> Result<()>,
    ) -> Result<()> {
        if let Some(scanner) = self.scanner() {
            // Bind column positions once per scan, not once per row. A
            // declared column with no backing data emits a borrowed null.
            let projection = match scanner {
                Scan::Indexed(schema, _) if schema != &self.fields => Some(
                    self.fields
                        .iter()
                        .map(|field| schema.iter().position(|s| s == field))
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            };
            let mut scan = |range| match scanner {
                Scan::Fixed(_, read) => read(range, &mut emit),
                Scan::Indexed(_, read) => read(range, projection.as_deref(), &mut emit),
            };
            if let Some(check) = self.check {
                for offset in (range.start..range.end).step_by(CHECK_INTERVAL) {
                    check()?;
                    scan(offset..range.end.min(offset.saturating_add(CHECK_INTERVAL)))?;
                }
                return Ok(());
            }
            return scan(range);
        }
        for i in range {
            let row = self.row(i)?;
            let cells = self
                .fields
                .iter()
                .map(|k| Cell::Json(Cow::Borrowed(&row[k])))
                .collect::<Vec<_>>();
            emit(&cells)?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize)]
    struct Row<'a> {
        term: &'a str,
        weight: f64,
        id: i64,
    }
    fn cells<'a>(row: &'a Row<'_>) -> [Cell<'a>; 3] {
        [
            Cell::Text(row.term),
            Cell::number(row.weight),
            Cell::number(row.id),
        ]
    }

    #[test]
    fn stop_between_output_blocks_leaves_no_published_workbook() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let data = (0..CHECK_INTERVAL * 3)
            .map(|i| Row {
                term: "语料导出",
                weight: 0.5,
                id: i as i64,
            })
            .collect::<Vec<_>>();
        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("cancel.xlsx");
        let blocks = AtomicUsize::new(0);
        let stop = || {
            ensure!(blocks.fetch_add(1, Ordering::Relaxed) == 0, "stopped");
            Ok(())
        };
        let fields = ["term", "weight", "id"];
        for mut t in [
            Sheet::typed("a", "一", &data)?,
            Sheet::flat("a", "一", &data, fields, cells)?,
        ] {
            t.set_checkpoint(&stop);
            let reset = || blocks.store(0, Ordering::Relaxed);
            reset();
            let mut emitted = 0;
            assert!(
                t.visit(0..t.count, |_| {
                    emitted += 1;
                    Ok(())
                })
                .is_err()
            );
            assert_eq!(emitted, CHECK_INTERVAL);
            reset();
            assert!(write_workbook(std::slice::from_ref(&t), &path).is_err());
            assert!(!path.exists());
            reset();
            assert!(t.write_json(&mut std::io::sink()).is_err());
        }
        let retry = Sheet::flat("a", "一", &data, fields, cells)?;
        write_workbook(&[retry], &path)?;
        assert!(path.is_file());
        Ok(())
    }
    #[test]
    fn direct_cells_and_serde_match_for_both_writers() -> Result<()> {
        let data = [
            Row {
                term: "=SUM(1)",
                weight: 0.25,
                id: 6,
            },
            Row {
                term: "  +123",
                weight: -2.0,
                id: -7,
            },
            Row {
                term: "文档,\n\"提及\"",
                weight: 1e-17,
                id: 9_876_543_210_987_654,
            },
            Row {
                term: "",
                weight: f64::NAN,
                id: i64::MIN,
            },
        ];
        let fields = ["term", "weight", "id"];
        let direct = Sheet::flat("a", "一", &data, fields, cells)?;
        let reference = Sheet::typed("a", "一", &data)?;
        assert!(direct.scan.is_some());
        assert_eq!(direct.digest()?, reference.digest()?);
        let scratch = tempfile::tempdir()?;
        let export = |name: &str, table: &Sheet<'_>| -> Result<(Vec<u8>, Vec<u8>)> {
            let csv = scratch.path().join(format!("{name}.csv"));
            let xlsx = scratch.path().join(format!("{name}.xlsx"));
            write_csv(table, &csv)?;
            write_workbook(std::slice::from_ref(table), &xlsx)?;
            let mut x = zip::ZipArchive::new(std::fs::File::open(xlsx)?)?;
            let mut sheet = Vec::new();
            std::io::Read::read_to_end(&mut x.by_name("xl/worksheets/sheet1.xml")?, &mut sheet)?;
            Ok((std::fs::read(csv)?, sheet))
        };
        let a = export("direct", &direct)?;
        assert!(std::str::from_utf8(&a.0)?.contains("'=SUM(1),0.25,6"));
        assert_eq!(a, export("reference", &reference)?);
        let json = data
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()?;
        let indexed = Sheet::indexed("a", "一", reference.fields.clone(), json.len(), |i, j| {
            &json[i][fields[j]]
        })?;
        assert_eq!(indexed.digest()?, reference.digest()?);
        assert_eq!(a, export("indexed", &indexed)?);
        assert!(
            Sheet::indexed("a", "一", vec!["x".into(), "x".into()], 0, |_, _| {
                &Value::Null
            })
            .is_err()
        );
        let mismatch = Sheet::flat("a", "一", &data, ["weight", "term", "id"], cells)?;
        assert!(mismatch.scan.is_none());
        let mut rotated = direct.clone();
        rotated.fields.rotate_left(1);
        assert_ne!(a, export("rotated", &rotated)?);
        let declared = ["weight".to_owned(), "missing".into(), "term".into()];
        let ordered = indexed.with_declared_columns(&declared);
        assert_eq!(ordered.fields, ["weight", "missing", "term", "id"]);
        assert!(ordered.scanner().is_some());
        let reference = reference.with_declared_columns(&declared);
        assert_eq!(ordered.digest()?, reference.digest()?);
        assert_eq!(
            export("projected", &ordered)?,
            export("projected-json", &reference)?
        );
        assert!(ordered.select_rows(&[1])?.scanner().is_none());
        Ok(())
    }
}
