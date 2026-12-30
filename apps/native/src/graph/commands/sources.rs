//! Explicit user gesture → bounded preview → confirmation → project asset.
//! The editable graph only changes once the worker publishes the asset.
use super::*;

fn size(v: &Value) -> String {
    let n = v.as_u64().unwrap_or_default();
    if n >= 1 << 20 {
        format!("{:.2} MiB", n as f64 / 1048576.)
    } else if n >= 1024 {
        format!("{:.1} KiB", n as f64 / 1024.)
    } else {
        format!("{n} 字节")
    }
}
impl Studio {
    pub(super) fn choose_table_file(
        &mut self,
        id: String,
        v: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = self.pid().to_owned();
        let workflow = self.graph.draft.workflow_id.clone();
        self.choose_files(
            crate::files::Kind::Table,
            move |s, paths, w, cx| {
                if project != s.pid() || workflow != s.graph.draft.workflow_id {
                    s.notice.attention("项目或工作流已切换，请重新选择表格");
                } else if let Some(path) = paths.first() {
                    s.send(
                        Op::InspectTableSource,
                        json!({"node_id":id,"path":path,
                    "draft":{"workflow_id":workflow,"label":v["_label"],"enabled":v["_enabled"]}}),
                        w,
                        cx,
                    );
                }
            },
            w,
            cx,
        )
    }
    pub(crate) fn table_source_preview(
        &mut self,
        preview: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if preview["project_id"] != self.pid()
            || preview["draft"]["workflow_id"] != self.graph.draft.workflow_id
        {
            self.notice.attention("项目或工作流已切换，未接入表格");
            return;
        }
        let info = &preview["info"];
        let names = rows(&info["columns"])
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        let mut fields=vec![
            Item::note("文件与规模",format!("{} · {} 行 × {} 列 · 原文件 {}",field(info,"filename"),info["row_count"],names.len(),size(&info["source_bytes"]))),
            Item::pick("storage","本次怎样保留","snapshot",vec![
                ("snapshot".into(), format!("项目快照 · 约 {}",size(&info["snapshot_bytes"]))),
                ("reference".into(),"引用本机路径 · 运行前核对内容".into())])
            .hint("快照随项目移动。引用只保存校验和及配置，每次运行都需要原文件。派生表和导出的文件另占空间。")
        ];
        let sheets = rows(&preview["sheets"]);
        let worksheet = field(&info["options"], "worksheet").to_owned();
        if sheets.len() > 1 {
            fields.push(
                Item::pick(
                    "sheet",
                    "工作表",
                    &worksheet,
                    sheets
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|s| (s.to_owned(), s.to_owned()))
                        .collect(),
                )
                .hint("切换工作表后会再次预览，尚未接入项目。"),
            );
        }
        let sample = rows(&preview["preview"])
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let cells = names
                    .iter()
                    .take(6)
                    .map(|k| format!("{k}  {}", clip(&string(&r[*k]), 20)))
                    .collect::<Vec<_>>()
                    .join("  ·  ");
                [format!("第 {} 行", i + 1), cells]
            })
            .collect();
        fields.push(Item::paired_note("前 5 行 · 最多 6 列", sample));
        fields.push(Item::note("文件校验值 · SHA-256", field(info, "sha256")));
        self.show(Form::new("接入数据表",fields).detail("检查表头和数据，再将表格接入当前节点。原文件保持不变。")
            .commit("确认选择",move|s,v,w,cx|{
                let sheet=field(&v,"sheet");
                let mut data=json!({"node_id":preview["node_id"],"path":preview["path"],"draft":preview["draft"],
                    "sha256":preview["info"]["sha256"],"options":preview["info"]["options"],"binding":preview["binding"],"storage":v["storage"]});
                if !sheet.is_empty()&&sheet!=worksheet{
                    data["options"]["worksheet"]=sheet.into();
                    data["options"]["header_row"]=Value::Null;
                    s.send(Op::InspectTableSource,data,w,cx)
                }else{
                    s.send(Op::StoreTableSource,data,w,cx)
                }
                Ok(())
            }),w,cx)
    }
    pub(crate) fn table_source_ready(&mut self, reply: Value) {
        let id = field(&reply, "node_id");
        let draft = &reply["draft"];
        if reply["project_id"] != self.pid()
            || draft["workflow_id"] != self.graph.draft.workflow_id
            || !self
                .graph
                .draft
                .node(id)
                .is_some_and(|n| n.node_type == "table_input")
        {
            self.notice
                .attention("表格已加入项目，请在数据表输入节点重新选择。");
            return;
        }
        self.graph.start_edit();
        let n = self.graph.draft.node_mut(id).unwrap();
        n.config["artifact_id"] = reply["source"]["id"].clone();
        n.config["table_text"] = "".into();
        n.ui_state["bypassed"] = json!(draft["enabled"] == false);
        let label = field(draft, "label").trim();
        if !label.is_empty() {
            n.label = label.to_owned();
        }
        self.notice.done(format!(
            "已接入 {} 行数据 · 保存工作流后保留连线",
            reply["source"]["row_count"]
        ));
    }
}
