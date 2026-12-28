//! Explain what a field changes and how to check it from the workbench.
//! Keep these separate from validation and from the user's editable values.
pub(super) fn explain(
    scene: &str,
    key: &str,
    lesson: bool,
) -> Option<(&'static str, &'static str)> {
    Some(match (scene, key) {
        ("export", "xlsx") => (
            "Excel 工作簿把多张结果表放在一个文件里，适合筛选和核算。",
            "勾选后，打开导出的工作簿，用底部的工作表标签切换结果。",
        ),
        ("export", "csv") => (
            "CSV 把每张表分别保存成文本文件，便于在其他工具里继续分析。",
            "打开文件先核对第一行的列名。要看报告省略的记录，可以用这份完整表。",
        ),
        ("export", "png") => (
            "PNG 保存一张可以放进报告的图，图里看不到每一条原始记录。",
            "还要复核数值时，同时勾选 CSV 或 Excel。图的内容取决于这次运行生成的数据。",
        ),
        ("export", "html") => (
            "HTML 是能在浏览器里打开的报告。每张表默认只预览前 12 行。",
            "用报告快速浏览摘要和图表。需要查第 13 行以后的数据时，打开 CSV 或 Excel。",
        ),
        ("export", "from_snapshot") => (
            "重新生成会读取这次运行保存的结果来补齐文件，不会按现在的参数再算一遍。",
            if lesson {
                "勾选四种格式和这一项。点「开始导出」，完成后打开文件夹核对四种文件。"
            } else {
                "要补齐格式时勾选，再点「开始导出」。要反映新参数，先重新运行流程。"
            },
        ),
        ("export", "include_audit") => (
            "审计记录能追查一条规则怎样改动原始内容，也可能包含具体原文。",
            "需要复查规则时勾选。对外分享前核对明细里是否含有敏感信息。",
        ),
        ("experiment", "name") => (
            "实验名称帮你从一系列运行中找回同一组比较。",
            "用想验证的问题命名，例如「词长对高频词的影响」。",
        ),
        ("experiment", "param") => (
            "变量由节点和参数组成。只有这个参数会随方案改变，其他设置沿用已保存的工作流。",
            "选定一项，点「设置取值」。下一步会列出它在原工作流中的值。",
        ),
        ("experiment-values", "@0") => (
            "这里显示实验选中的节点和参数，当前值来自已保存的工作流。",
            "先核对参数名称和当前值。下面填写的是用来和它比较的新值。",
        ),
        ("experiment-values", "base") => (
            "基准组沿用工作流当前的值，便于和新方案比较。",
            "保留勾选就不用再填当前值。关掉时，至少还要给出两个不同的取值。",
        ),
        ("experiment-values", "values") => (
            "每个数值对应一组方案。取值范围由刚才所选的参数决定。",
            "每行写一个不同的值。点「保存实验」后先核对方案，点「运行实验」才开始计算。",
        ),
        ("review", "kind") => (
            "修订类型决定下一步要提供哪些信息。合并词项和统一机构名称会影响不同的数据。",
            "按实际问题选择一类，点「填写建议」检查要修改的对象。",
        ),
        ("review", "reason") => (
            "复核时可以根据这段说明回到原文核实。",
            "可写文档编号和判断理由，也可以留空。",
        ),
        ("review-terms", "dictionary_kind") => (
            "词表类型决定这条建议通过后会写入哪一类规则。",
            "例如要统一不同叫法时选标准词，想排除一个常见词时选停用词。",
        ),
        ("review-terms", "source_term") => (
            "原词是要匹配的写法。从结果进入时，这里可能已经带入了选中的词。",
            "对照原文核对拼写和空格，确认它是想修改的对象。",
        ),
        ("review-terms", "target_term") => (
            "目标词是希望使用的新写法。合并词项需要填，停用词等规则可以留空。",
            "点「加入队列」只会保存建议。复核通过并应用后，对应的规则才会改变。",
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
