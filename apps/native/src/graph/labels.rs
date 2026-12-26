//! Short labels for overview zoom. Match the *display name* so a user's
//! renamed branch is never replaced with its original catalog label.
pub(super) const INDEX_ZOOM: f32 = 0.205;
pub(super) const COMPACT_ZOOM: f32 = 0.73;

fn short(label: &str) -> &str {
    match label {
        "语料输入" => "语料",
        "词表输入" => "词表",
        "按元数据筛选" => "筛元数据",
        "语料抽样" => "抽样",
        "文档去重" => "去重",
        "元数据标准化" => "元数据",
        "语料切分" => "切分",
        "合并语料" => "合并",
        "条件路由" => "路由",
        "选择词表分表" => "选词表",
        "叠加临时词表规则" => "临时词表",
        "基础清洗" => "清洗",
        "统一写法" => "规范",
        "套用词表" => "用词表",
        "过滤词项" => "过滤",
        "聚焦词项" => "聚焦",
        "词频统计" => "词频",
        "词项文档分析" => "词与文档",
        "词项年份分析" => "词与年份",
        "共现分析" => "共现",
        "特征词筛选" => "特征词",
        "关键词提取" => "提关键词",
        "关键词聚类" => "词聚类",
        "机构关键词分析" => "机构词",
        "机构主题分析" => "机构主题",
        "文档聚类" => "文聚类",
        "人工复核门禁" => "人工复核",
        "连接结果表" => "连表",
        "关键性分析" => "关键性",
        "主路径分析" => "主路径",
        "相似度计算" => "相似度",
        "保存 CSV" => "CSV",
        "保存 PNG" => "PNG",
        "保存 XLSX" => "XLSX",
        "保存 HTML 报告" => "HTML",
        s => s,
    }
}

// Conservative widths in tenths of an em. GPUI also truncates the final
// span for nonstandard fonts. Keep both ends when abbreviating an instance.
fn units(c: char) -> usize {
    match c {
        '0'..='9' | 'a'..='z' => 7,
        ' '..='~' => 9,
        _ => 10,
    }
}
fn fits(label: &str, budget: usize) -> bool {
    label.chars().map(units).sum::<usize>() <= budget
}

pub(super) fn compact(label: &str, zoom: f32) -> (String, f32) {
    let label = label.trim();
    let width = ((super::WIDTH - 16.) * zoom - 5.).max(12.);
    let font = (zoom * 22.).clamp(10., 12.5);
    let budget = (width * 10. / font).floor() as usize;
    if fits(label, budget) {
        return (label.into(), font);
    }
    let brief = short(label);
    if matches!(brief, "CSV" | "PNG" | "XLSX" | "HTML") {
        return (
            brief.into(),
            (width / (brief.len() as f32 * 0.76)).clamp(8., font),
        );
    }
    if fits(brief, budget) {
        return (brief.into(), font);
    }
    let tiny = match brief {
        "词与文档" => "词文",
        "特征词" => "特征",
        "相似度" => "相似",
        "主路径" => "路径",
        "元数据" => "元数据",
        "关键性" => "关键性",
        "词与年份" => "词年",
        "机构主题" => "机构题",
        "提关键词" => "提词",
        "词聚类" => "词簇",
        "文聚类" => "文簇",
        "用词表" => "用表",
        "人工复核" => "复核",
        "临时词表" => "临时",
        "选词表" => "选表",
        "时间分桶" => "分桶",
        "网络指标" => "指标",
        "链接预测" => "预测",
        "分组比较" => "组比",
        "结果门禁" => "门禁",
        "社区发现" => "社区",
        "技术分类" => "分类",
        "主题建模" => "主题",
        "聚类评估" => "评估",
        "构建网络" => "建网",
        "技术指标" => "技术",
        "筛元数据" => "筛选",
        s => s,
    };
    if fits(tiny, budget) {
        return (tiny.into(), font);
    }
    if fits(tiny, (width * 10. / 9.) as usize) {
        return (tiny.into(), 9.);
    }
    if tiny.chars().count() == 3 && label != brief {
        return (tiny.into(), (width / 3.).clamp(8., font));
    }
    let first = label.chars().next().unwrap_or(' ');
    let mut remaining = budget.saturating_sub(units(first));
    let mut name = first.to_string();
    if remaining >= 30 {
        remaining -= 10;
        name.push('…');
    }
    let mut end = label.len();
    for (i, c) in label.char_indices().rev() {
        if units(c) > remaining || i == 0 {
            break;
        }
        remaining -= units(c);
        end = i;
    }
    name.push_str(&label[end..]);
    (name, font)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overview_retains_meaning_and_distinct_custom_suffixes() {
        for zoom in [INDEX_ZOOM, 0.22, 0.24, 0.31] {
            assert_eq!(compact("保存 XLSX", zoom).0, "XLSX");
            assert_eq!(compact("保存 HTML 报告", zoom).0, "HTML");
        }
        let defaults = [
            "词项文档分析",
            "词项年份分析",
            "机构主题分析",
            "机构关键词分析",
            "保存 CSV",
            "保存 XLSX",
            "关键词聚类",
            "文档聚类",
            "关键词提取",
            "词频统计",
        ];
        for z in [0.24, 0.365, 0.42, 0.6] {
            let labels = defaults
                .iter()
                .map(|label| compact(label, z).0)
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(labels.len(), defaults.len());
            let a = compact("共现分析·窗口5", z).0;
            let b = compact("共现分析·窗口11", z).0;
            assert_ne!(a, b);
            assert!(a.ends_with('5') && b.ends_with("11"));
        }
        assert_eq!(compact("词项年份分析", 0.6).0, "词项年份分析");
        assert_eq!(compact("语料输入", 0.37).0, "语料输入");
        assert_eq!(compact("自定义🍁", 0.4).0, "自定义🍁");
    }
}
