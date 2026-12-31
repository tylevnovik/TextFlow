//! A standard results action. Historical and current views point at the
//! same immutable artifact. Merely opening or dismissing creates no file.
use super::*;
use textflow_core::engine::PagePreview;

impl Studio {
    pub(crate) fn has_panel(&self) -> bool {
        self.trace_origin().is_some_and(|(_, a)| {
            textflow_core::result_base(field(a, "result_key")) == "report_panels"
                && a["row_count"] != 0
        })
    }
    pub(crate) fn panel_button(&self, p: Palette, cx: &Context<Self>) -> impl IntoElement + use<> {
        overview::tutorial::probe("preview-panel",
            link("preview-panel","预览整图",p).guided(self,p)
                .on_click(cx.listener(|s,_,w,cx|{
                    let Some((r,a))=s.trace_origin() else{return};
                    let q=json!({"run_id":r["run_id"],"artifact_id":a["artifact_id"],"result_key":a["result_key"]});
                    s.orb_yield_to_figure(w,cx);
                    s.send(Op::PreviewPanel,q,w,cx);
                })))
    }
    pub(crate) fn show_panel(
        &mut self,
        v: Value,
        page: PagePreview,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.trace_origin().is_some_and(|(r, a)| {
            v["run_id"] == r["run_id"] && v["artifact_id"] == a["artifact_id"]
        }) {
            return;
        }
        let ratio = page.width as f32 / page.height as f32;
        let Some(pixels) = ::image::RgbaImage::from_raw(page.width, page.height, page.bgra) else {
            self.notice.attention("预览图像尺寸不符，请重新打开");
            return;
        };
        let image = std::sync::Arc::new(RenderImage::new([::image::Frame::new(pixels)]));
        let title = format!("预览整图 · {}", field(&v, "title"));
        let note = if v["partial"] == true {
            "部分完成 · 只含本次成功的图表。"
        } else {
            ""
        };
        let detail = format!(
            "{note}{} 张图 · 整图宽 {} 毫米 · PNG 320 DPI 和 SVG 矢量图。双击缩放，放大后拖动查看。保存时保留整图。",
            v["count"], v["width_mm"]
        );
        let mut f=Form::new(title,vec![Item::illustration("整图",image,ratio)])
            .dismiss_label("关闭")
            .guide_on_request("从左到右核对标题、图注和图例。坐标独立时，请先看各图刻度再比较高低。关闭不会写文件。要调整顺序、宽度或共用坐标，请回到工作流双击「组合报告」，修改后重新运行。")
            .commit("保存 PNG 和 SVG",move|s,_,w,cx|{
                anyhow::ensure!(s.trace_origin().is_some_and(|(r,a)| v["run_id"]==r["run_id"] && v["artifact_id"]==a["artifact_id"]),"所选结果已变化，请重新打开预览");
                s.send(Op::ExportProject,json!({"run_id":v["run_id"],"scope":"current","current_table":v["result_key"],"formats":["png","svg"],"panel_preview":v}),w,cx);
                Ok(())
            });
        f.detail = detail;
        self.show(f, w, cx);
    }
}
