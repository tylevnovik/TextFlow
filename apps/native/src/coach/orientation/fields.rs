//! Explain what a field changes and how to check it from the workbench.
//! Keep these separate from validation and from the user's editable values.
pub(super) fn explain(
    scene: &str,
    key: &str,
    lesson: bool,
) -> Option<(&'static str, &'static str)> {
    Some(match (scene, key) {
        ("reader", "text_unit") => (
            "按行、按段和按整个文件读，同一份材料能分出不同的篇数。",
            "对照原文件，选一种能把同一篇内容放在一起的方式。点「重新预览」核对篇数。",
        ),
        ("reader", "json_path") => (
            "JSON 的外层可以是整本书，里面还可以有一份逐章排列的清单。这就是不同的层级。",
            "需要按章分析时，在列表里选章节清单所在的路径，再核对读出的条数。",
        ),
        ("reader", "encoding") => (
            "字符编码决定如何把文件里的数据还原成文字。选错时，中文可能会变成一串乱码。",
            "原文显示正常就保持自动识别。若有乱码，试着按保存文件时的编码重新预览。",
        ),
        ("reader", "header_row") => (
            "写着列名的这一行叫表头。它上面可能还有说明和总标题。",
            "用原表对照行号。预览中每个列名都应该出现在对应内容旁边。",
        ),
        ("reader", "delimiter") => (
            "表格中的列靠逗号或制表符等记号分开。",
            "如果标题和正文挤在同一列，按原文件实际使用的记号选择分隔符。",
        ),
        ("reader", "worksheet") => (
            "Excel 文件可以包含多张工作表。本次只从其中一张读入记录。",
            "选每一行都包含原文的明细表。若第一张只有说明，改选后再预览。",
        ),
        ("quick-options", "preview_three") => (
            "中文句子里的词通常没有空格隔开。软件要先分清哪些字组成一个词，才能数这个词出现了几次。",
            "勾选后只看列表开头的三篇。点「开始统计」，再点「试切过程」，检查人名、地名有没有被拆开。",
        ),
        ("quick-options", "short_reviews") => (
            "评论里单独一个“贵”就能表达看法。这个选项会保留单字，也会把“不满意”等常见说法作为一个整体。",
            "分析短评时可以试用，再回原文核对说话人的意思。同一个人可以写好几次“满意”。",
        ),
        ("quick-options", "dictionary") => (
            "词表记录了你希望软件怎样处理某些词。例如，可以把机构的简称和全名算在一起。",
            "如果统计结果里只剩一种写法，到「词表中心」检查已启用的规则。关掉这里的选项也能再算一次做比较。",
        ),
        ("quick-options", "regex") => (
            "有些规则会按一类文字共有的写法查找并替换内容，比如格式相同而数字不同的编号。这种写法叫正则表达式。",
            "这个选项要和上面的词表开关一起用。若编号本身很重要，先检查词表里有没有会改动编号的规则。",
        ),
        ("quick-options", "numbers") => (
            "勾选后，像“2024”这样的纯数字就不会单独计数。",
            "如果要核对某个年份在正文里出现了几次，保留数字。按发表年份分组则要看每篇文章的年份字段。",
        ),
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
                "选「仅当前表」，用 CSV 或 Excel 保存这张表。"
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
                .contains("仅当前表")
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
