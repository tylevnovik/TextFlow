use super::*;
use gpui_liquid_glass::Form as GlassForm;

impl Studio {
    pub fn inspect_example(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let path = std::env::current_exe()
            .ok()
            .map(|exe| exe.with_file_name("term-share.wasm"));
        #[cfg(feature = "capture")]
        let path = std::env::var_os("TEXTFLOW_TEST_WASM")
            .map(PathBuf::from)
            .or(path);
        if let Some(path) = path.filter(|file| file.is_file()) {
            self.send(Op::InspectPlugin, json!({"path":path}), w, cx);
        } else {
            self.notice
                .attention("未找到随包示例。请点“安装插件”选择 term-share.wasm 文件。");
            cx.notify()
        }
    }
    pub fn pick_plugin(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.choose_files(
            files::Kind::Plugin,
            |s, files, w, cx| {
                if !files[0]
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("wasm"))
                {
                    s.notice
                        .error("请选择 .wasm 文件。旧版 Python 插件需改写为 Wasm 插件。");
                    return;
                }
                s.send(Op::InspectPlugin, json!({"path":files[0]}), w, cx);
            },
            w,
            cx,
        );
    }

    pub fn plugin_info(&mut self, entry: Value, w: &mut Window, cx: &mut Context<Self>) {
        let m = &entry["manifest"];
        let installing = entry["path"].is_string();
        let hash = field(&entry, "sha256");
        let mut fields = vec![Item::note(
            "插件",
            format!(
                "{}   ·   v{}   ·   {}",
                field(m, "name"),
                field(m, "version"),
                field(m, "id")
            ),
        )];
        if !field(m, "description").is_empty() {
            fields.push(Item::note("说明", field(m, "description")));
        }
        if !rows(&m["params"]).is_empty() {
            let values = rows(&m["params"])
                .iter()
                .map(|p| {
                    let value = match p["default"].as_bool() {
                        Some(true) => "开".to_owned(),
                        Some(false) => "关".to_owned(),
                        None => string(&p["default"]),
                    };
                    format!("{}    {}", field(p, "label"), value)
                })
                .collect::<Vec<_>>()
                .join("\n");
            fields.push(Item::note("默认参数", values));
        }
        if let Some(v) = m.get("schema") {
            if let Ok(schema) = serde_json::from_value::<textflow_core::TableContract>(v.clone()) {
                for (k, description) in schema.description() {
                    fields.push(Item::note(k, description));
                }
            }
        } else {
            fields.push(Item::note(
                "表结构",
                "作者未指定列。运行后按结果识别，空表可能没有列名。",
            ));
        }
        fields.push(Item::note("运行范围","每次执行时检查文件和启用状态。单张输入、输出各限 10 万行和 8 MiB。输出最多 128 列、50 万个单元格。"));
        fields.push(Item::note("文件校验值 · SHA-256", hash));
        let form = if installing {
            fields.push(Item::note("来源", field(&entry, "path")));
            let exists = self
                .ws
                .wasm_plugins
                .iter()
                .any(|p| field(p, "sha256") == hash);
            let request = json!({"path":entry["path"],"sha256":hash});
            Form::new("确认安装插件",fields).with_role(forms::FormRole::InstallPlugin)
                .detail("仅安装可信来源的文件。插件可读取连接到它的输入表和参数，无法直接访问本地文件或网络。安装后本机所有项目均可使用。")
                .commit(if exists{"重新安装并启用"}else{"安装并启用"},move|s,_,w,cx|{
                    s.send(Op::InstallPlugin,request.clone(),w,cx);
                    Ok(())
                })
        } else {
            let digest = hash.to_owned();
            Form::new("插件详情", fields)
                .with_role(forms::FormRole::PluginDetails)
                .detail(
                    "工作流按完整校验值锁定插件版本。迁移到另一台电脑时，请在那里安装同一个文件。",
                )
                .commit("复制校验值", move |s, _, _, cx| {
                    s.copy(digest.clone(), cx);
                    Ok(())
                })
        };
        self.show(form, w, cx)
    }

    pub fn plugin_card(&self, p: Palette, cx: &Context<Self>) -> Div {
        let form = GlassForm::new(p);
        let install = button("install-wasm", Icon::Plus, "安装插件", false, cx)
            .on_click(cx.listener(|s, _, w, cx| s.pick_plugin(w, cx)));
        let example = self
            .ws
            .wasm_plugins
            .iter()
            .position(|e| e["manifest"]["id"] == "studio.term-share");
        let mut card = form
            .card()
            .child(
                form.actions()
                    .gap(px(8.))
                    .child(form.section("表格插件"))
                    .child(badge("Wasm", teal(p)))
                    .child(gap())
                    .child(self.setting_control("install-wasm", install, p))
                    .map(|d| self.orb_region(d.relative(), "plugins-install")),
            )
            .child(form.hint("在工作流的“分析”中添加插件，连接输入表与导出节点。使用本机计算。"));
        if self.ws.wasm_plugins.is_empty() {
            card = card.child(self.setting_control(
                "plugin-info",
                form.hint("尚未安装插件。安装后可在这里查看版本、参数和校验值。"),
                p,
            ));
        }
        if example.is_none() {
            let inspect = link("inspect-example", "查看随包示例", p)
                .on_click(cx.listener(|s, _, w, cx| s.inspect_example(w, cx)));
            card = card.child(
                form.actions()
                    .gap(px(8.))
                    .child(tiny("用词频表算出每个词的占比。", p))
                    .child(self.setting_control("inspect-example", inspect, p))
                    .map(|d| self.orb_region(d.relative(), "plugins-example")),
            );
        }
        for (i, entry) in self.ws.wasm_plugins.iter().enumerate() {
            let m = &entry["manifest"];
            let hash = field(entry, "sha256").to_owned();
            let enabled = entry["enabled"] == true;
            let detail = entry.clone();
            let details = link(("wasm-details", i), "详情", p)
                .on_click(cx.listener(move |s, _, w, cx| s.plugin_info(detail.clone(), w, cx)));
            // An installed example has its own details instead of an install link.
            let details = if example == Some(i) && self.coach_target() == Some("inspect-example") {
                self.setting_control("inspect-example", details, p)
            } else if i == 0 {
                self.setting_control("plugin-info", details, p)
            } else {
                col().flex_shrink_0().child(details)
            };
            card = card.child(hairline(p)).child(
                row()
                    .id(("wasm-row", i))
                    .gap(px(10.))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(bold(clip(field(m, "name"), 32), 14., ink(p)).truncate())
                            .child(tiny(
                                format!("v{}   ·   {}", field(m, "version"), clip(&hash, 12)),
                                p,
                            )),
                    )
                    .child(details)
                    .child(Switch::new(
                        "wasm-enable",
                        "启用",
                        enabled,
                        cx.listener(move |s, _, w, cx| {
                            s.send(
                                Op::SetPluginEnabled,
                                json!({"sha256":hash,"enabled":!enabled}),
                                w,
                                cx,
                            )
                        }),
                    ))
                    .when(i == 0, |d| self.orb_region(d.relative(), "plugins-entry")),
            );
        }
        card
    }

    pub fn pick_migration(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.choose_files(
            files::Kind::Migration,
            |s, files, w, cx| s.review_migration(files[0].clone(), w, cx),
            w,
            cx,
        )
    }

    pub fn review_migration(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if !path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("project.json"))
            && !path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("tfproj") || ext.eq_ignore_ascii_case("zip")
            })
        {
            self.notice
                .attention("请选择旧项目目录里的 project.json，或 .tfproj / .zip 项目包");
            return;
        }
        self.show(Form::new("迁移旧项目",vec![
            Item::note("来源",path.display().to_string()),
            Item::note("迁移范围","语料、词表、工作流和可读取的历史记录。迁移完成后会列出需要检查的内容。"),
            Item::note("复算方式","新副本使用 Rust 原生计算，切词、关键词和聚类结果可能有差异。旧版 Python 插件不会运行，请改用 Wasm 插件。")
        ]).detail("在本地创建独立副本，保留原项目和原始清单。")
            .commit("创建迁移副本",move|s,_,w,cx|{
                s.send(Op::ImportProjectPackage,json!({"path":path,"migrate":true}),w,cx);
                Ok(())
            }),w,cx);
    }

    pub fn migration_report(&mut self, r: &Value, w: &mut Window, cx: &mut Context<Self>) {
        let mut fields = vec![
            Item::note(
                "新项目",
                self.project().map(|p| p.name.as_str()).unwrap_or_default(),
            ),
            Item::note(
                "已迁移",
                format!(
                    "{} 篇文档   ·   {} 条词典记录   ·   {} 个流程\n{} 次运行   ·   {} 张结果表   ·   {} 件产物",
                    r["documents"],
                    r["dictionary_entries"],
                    r["workflows"],
                    r["runs"],
                    r["result_tables"],
                    r["artifacts"]
                ),
            ),
        ];
        let warnings = rows(&r["warnings"]);
        if !warnings.is_empty() {
            fields.push(Item::note(
                &format!("需要核对 · 共 {} 项", warnings.len()),
                warnings
                    .iter()
                    .take(6)
                    .map(|warn| format!("• {}", clip(&string(warn), 160)))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        fields.push(Item::note("完整报告", field(r, "report")));
        let path = PathBuf::from(field(r, "report"));
        self.show(
            Form::new("迁移副本已创建", fields)
                .detail("原项目保持不变。请先核对报告，再用新副本运行工作流。")
                .commit("定位报告", move |_, _, _, cx| {
                    cx.reveal_path(&path);
                    Ok(())
                }),
            w,
            cx,
        )
    }
}
