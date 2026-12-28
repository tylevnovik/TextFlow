//! Explain what a field changes and how to check it from the workbench.
//! Keep these separate from validation and from the user's editable values.
pub(super) fn explain(
    scene: &str,
    key: &str,
    lesson: bool,
) -> Option<(&'static str, &'static str)> {
    Some(match (scene, key) {
        ("export", "xlsx") => (
            "多张结果表放进一个 Excel 文件。",
            "打开后，点底部的工作表标签换表。",
        ),
        ("export", "csv") => (
            "每张表单独存成一个 CSV 文件。",
            "只想把词频表交给别人时，发对应的文件就行。",
        ),
        ("export", "png") => (
            "有可绘制的数据时，图表会存成 PNG 图片。",
            "图片可以直接插入报告。还要查具体数值，就同时勾选 Excel 或 CSV。",
        ),
        ("export", "html") => (
            "在浏览器里打开 HTML 报告，每张表默认只显示前 12 行。",
            "想看完整表格，记得同时勾选 CSV 或 Excel。",
        ),
        ("export", "from_snapshot") => (
            "用这次运行保存的表格生成新文件，不会重跑分析。",
            if lesson {
                "勾选四种格式和这一项，再点「开始导出」。"
            } else {
                "比如上次只存了 CSV，现在想补一份报告，就勾选这项和 HTML。"
            },
        ),
        ("export", "include_audit") => (
            "勾选后会多导出一些明细，比如哪个词被哪条规则改过。",
            "明细可能含有原文片段，分享前先检查内容。",
        ),
        ("experiment", "name") => (
            "这个名字会出现在实验列表里。",
            "可以直接写要比较的内容，比如「最小词频 1 和 3」。",
        ),
        ("experiment", "param") => (
            "各组只改选中的这一项，其他设置沿用已保存的工作流。",
            "例如选「过滤词项 · 最小词频」，再点「设置取值」。",
        ),
        ("experiment-values", "@0") => (
            "「当前值」是工作流上次保存的设置。",
            "下面选的值只用于实验，原工作流会保留这个值。",
        ),
        ("experiment-values", "base") => (
            "勾选后，当前值会自动作为一组，下面不用再填它。",
            "取消勾选后，至少要填两个不同的数。",
        ),
        ("experiment-values", "values") => (
            "每行填一个数。比如最小词频要试 3 和 5，就分两行填。",
            "「保存实验」只保存方案，点「运行实验」才会开始计算。",
        ),
        ("review", "kind") => (
            "改一篇文章的标题选「文档修订」，统一机构名称选「机构归并」。",
            "选好后点「填写建议」，再填要改成什么。",
        ),
        ("review", "reason") => (
            "这段话留给复核的人看，可以不填。",
            "比如「第 5 篇用的是学校简称，地址和第 8 篇相同」。",
        ),
        ("review-terms", "dictionary_kind") => (
            "建议通过后，词条会写入所选的那类词表。",
            "统一不同写法选「标准词」，想跳过某个词选「停用词」。",
        ),
        ("review-terms", "source_term") => (
            "填结果表里原来出现的写法。",
            "比如要把「公交车」统一成「公共汽车」，这里填「公交车」。",
        ),
        ("review-terms", "target_term") => (
            "填合并后的写法，比如「公共汽车」。停用词可以留空。",
            "点「加入队列」只会保存建议。复核时确认应用后，词表才会变。",
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::explain;

    #[test]
    fn fields_are_scoped_and_do_not_imply_a_new_run() {
        for key in [
            "xlsx",
            "csv",
            "png",
            "html",
            "from_snapshot",
            "include_audit",
        ] {
            let (meaning, how) = explain("export", key, false).unwrap();
            assert!(meaning.chars().count() > 12 && how.chars().count() > 12);
            assert!(explain("editor", key, true).is_none());
        }
        assert!(
            explain("export", "html", false)
                .unwrap()
                .0
                .contains("12 行")
        );
        assert!(
            explain("export", "from_snapshot", true)
                .unwrap()
                .1
                .contains("四种格式")
        );
        assert!(
            !explain("export", "from_snapshot", false)
                .unwrap()
                .1
                .contains("四种格式")
        );
        assert!(
            explain("experiment-values", "base", false)
                .unwrap()
                .1
                .contains("至少")
        );
        assert!(
            explain("review-terms", "target_term", false)
                .unwrap()
                .1
                .contains("只会保存建议")
        );
    }
}
