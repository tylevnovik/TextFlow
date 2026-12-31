//! Column semantics for an observed result, shared by the inspector, field
//! chooser and offline reports. A column name without a producer has no unit.
//! Keep persisted codes stable. Allocate new codes if a denominator changes.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Measures = BTreeMap<String, Metric>;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Meaning {
    pub label: &'static str,
    pub unit: &'static str,
    pub definition: &'static str,
}

macro_rules! catalog {
    ($($id:ident ($label:literal, $unit:literal, $explain:literal)),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum Metric { $($id),+ }

        impl Metric {
            pub fn meaning(self) -> Meaning {
                match self {
                    $(Self::$id => Meaning { label: $label, unit: $unit, definition: $explain }),+
                }
            }
        }
    };
}
catalog! {
    NetworkDegree("制图时度数","端点数","在制图时入选的边中，统计这个顶点作为起点或终点出现的次数。自环计两次。后续只筛选展示行时不重算。"),
    NetworkCoordinate("图内坐标","比例","制图时确定的位置。横坐标由左到右、纵坐标由下到上，范围均为 0 到 1。仅表示图上的位置，不能当作关系强度。"),
    PopulationScore("总体标准分","总体标准差","减去本组平均值，再除以总体标准差。平方离差和除以组内有效行数 n。没有有效观测或组内为常量时为空。"),
    SampleScore("样本标准分","样本标准差","减去本组平均值，再除以样本标准差。平方离差和除以 n−1。有效记录不足两行或组内为常量时为空。"),
    ScaledRange("极差归一值","比例","减去本组最小值，再除以最大值与最小值之差。极差为零时为空。此数值不表示占比。"),
    ScaledShare("组内占比","比例","非负值除以本组所有有效行的合计。合计为零时为空。若先筛选或排序截取，分母只包含传入的行。"),
    ScaleCount("换算有效行数","行","本组中参与计算的数值个数。按组共享，同一组内不能相加。"),
    ScaleOffset("基准值","原列单位","标准分使用组内均值，极差归一使用组内最小值，占比使用零。"),
    ScaleDivisor("除数","原列单位","按换算方法使用总体标准差、样本标准差、极差或组内合计。零和未定义均不能作为除数。"),
    Correlation("相关系数","无量纲","Pearson 按数值计算线性相关，Spearman 对每对的有效样本取平均秩后计算相关。范围为 -1 到 1。不能据此判断因果或显著性。"),
    Paired("有效配对数","行","两列均有数值且符合所选缺失规则的来源行数。逐对排除时不同单元格的范围可能不同。"),
    PairExcluded("未配对数","行","全部来源行数减去这一对实际参与的行数。矩阵对称，不要将这些数字跨单元格相加。"),
    Tf("总词频","次","本次统计范围内的出现次数。同一篇里反复出现会重复计数。"),
    Df("含词文档数","篇","本次统计范围内至少出现一次该词的文档数。同一篇只计一次。"),
    TokenShare("保留词次占比","比例","总词频 ÷ 保留词次总数。只展示前几名或筛选结果行都不会改变分母。"),
    TfPerHit("含词篇均次数","次/篇","总词频 ÷ 含词文档数。未含该词的篇目不计入分母。"),
    Length("词长","字符","按 Unicode 标量值计数，包含词项中的空格。"),
    TotalTokens("保留词次总数","次","本次统计实际保留的词次，供各词计算占比。同一范围内各行重复列出，不可再相加。"),
    TotalDocs("范围内文档数","篇","送入本次统计的文档数，包括没出现该词的文档。各行共享分母。"),
    Coverage("文档覆盖率","比例","含词文档数 ÷ 范围内文档数。分母包含没出现该词的文档。"),
    FirstYear("首次出现","年","本次统计范围里该词出现的最早已知年份。"),
    LastYear("末次出现","年","本次统计范围里该词出现的最晚已知年份。"),
    DocumentOrder("语料内次序","序号","文档在当前分词路径中的位置，从 1 开始。排序词项长表时位置不变。可用于还原分组的初始化顺序，不能替代文档编号。"),
    WithinDoc("篇内词频","次","该文档内该词的实际出现次数。若限制篇内输出词数，汇总可见行会漏掉未入选的词。"),
    YearTf("年内词频","次","该年内出现的总次数。未列出的年份可能缺数据或未达输出门槛。"),
    YearDf("年内含词文档","篇","该年内有该词的文档数。同一篇只计一次。"),
    YearShare("年内词次占比","比例","年内词频 ÷ 当年保留的词次总数。显示词数限制不改变分母。"),
    Pair("共现次数","共现单位","按 count_unit 规定的文档或窗口计数。多个窗口可来自同一篇。"),
    PairDocs("共现文档","篇","发生共现的不同文档数，同一文档的窗口不重复计入。"),
    Units("统计单元总量","单元","本次关联计算的单元数。结合 count_unit 查看单元是整篇还是窗口。"),
    SingleSupport("单词支持度","单元","在共现计数使用的单元中含该词的单元数。"),
    PairScore("关联强度","分值","由 score_method 指定。不同算法的分数不可直接相加或混在一起排名。"),
    NeighborCosine("余弦相似度","分值","原矩阵两条非零向量归一化后的内积，范围 -1 到 1。箭头表示选中近邻的方向，不能说明先后或因果。"),
    NeighborRank("正向近邻名次","名次","从起点出发，按相似度降序、同分按编号升序。合并时若仅对方选中自己，此处为空。"),
    ReverseRank("反向近邻名次","名次","从终点出发时起点排第几。反向未入选或只查一个对象时为空。"),
    Similarity("相似度","分值","文档对在指定表示和度量下的相似程度。请同时核对 similarity_method。"),
    FeatureScore("特征词得分","分值","由所选特征评价方法计算。实际入选看 selected。"),
    LocalScore("篇内关键词得分","分值","仅在该篇候选词内比较。不同算法的分数范围和含义可能不同。"),
    GlobalScore("项目关键词得分","分值","按项目汇总策略或全库算法计算。不能与篇内分数相加。"),
    MixedScore("关键词得分","分值","先按 scope 区分篇内和项目，再比较同一范围、同一算法的分数。"),
    KeywordSupport("入选文档数","篇","逐篇提取中选中该词的文档数，受每篇取词数限制。全库直接计分时可能为空。"),
    Rank("原排名","名次","原计算范围中的顺序，从 1 开始。对输出行筛选或排序不会重新排名。"),
    MedoidDistance("距代表对象","余弦距离","等于 1 减去与组内代表对象的余弦相似度。代表对象是组内总余弦距离最小的实际成员。"),
    Distance("距所在组中心","余弦距离","等于 1 减去与本组中心的余弦相似度。二维图上的距离不能替代它。"),
    Coordinate("投影坐标","坐标值","当前投影中的位置。不同投影可能旋转或翻转，不能按坐标逐点直接比较。"),
    GroupSize("组内成员数","个对象","同组的每一行重复列出本组大小。汇总时每组只取一次。"),
    AssignedDocuments("组内文档数","篇","每个文档按该组的成员关系计一次。按词簇汇总时，同篇可以属于不同组，各组不能相加。"),
    CenterCosine("与组中心的平均余弦","无量纲","组内各文档与最终中心向量的余弦相似度的算术平均。计算使用原向量空间。"),
    WithInstitution("有机构的篇数","篇","组内能分配到至少一个有效机构的文档数，每篇计一次。先计篇数，再按规则分摊和筛选。"),
    WithoutInstitution("没有机构的篇数","篇","已分到该组却没有解析出任何机构的文档数。"),
    PublishedCells("保留单元数","个","组内达到最低篇数的机构单元数。分年统计时，同机构不同年份分别计数。"),
    ExcludedCells("被排除的单元数","个","组内至少有一篇但未达到最低篇数的机构单元。未观测到的组合不参加计算。"),
    AvailableCredit("筛选前计入篇数","篇","全部机构单元的贡献合计。分摊时各机构合计为一篇，全额计算时可超过有机构的篇数。"),
    PublishedCredit("筛选后计入篇数","篇","达到最低篇数的机构单元贡献合计。筛选依据是去重文档数，分摊不影响筛选。"),
    GroupSupport("参与文档数","篇","该组中出现本机构的不同文档数，分摊时仍按整篇计数。"),
    GroupCredit("计入篇数","篇","按所选机构统计方法分配给本机构的篇数。平均分摊时一篇文档的所有机构合计为 1。"),
    InstitutionTotal("机构计入总篇数","篇","本机构在统计期内所有分组的计入篇数总和，每组重复列出。"),
    InstitutionShare("机构内占比","比例","该组计入篇数 ÷ 本机构统计期内计入总篇数。同一机构同一统计期的各组占比合计为 1。"),
    GroupPopulation("组内有效文档数","篇","本组在统计期内能核对编号、有有效机构和所需年份的不同文档数。各机构共享分母。"),
    GroupCoverage("组内覆盖率","比例","参与文档数 ÷ 组内有效文档数。多机构署名时，按机构相加可能超过 100%。"),
    Agreement("调整兰德指数","指数","只比较已对齐对象是否同组，允许组号互换。1 代表分组一致，接近 0 表示接近随机基线。"),
    Dimension("向量维数","维","每个对象的特征维数。维数相同仍需核对表示空间和模型。"),
    Cell("混淆单元计数","个对象","真值为本行 actual、预测为 predicted 的对象数。每个已匹配对象只进一个单元。"),
    Support("真实类别样本数","个对象","同一真值类别的总数。在该行各预测类别下重复列出。"),
    Predicted("预测类别样本数","个对象","同一预测类别的总数。在各真值类别下重复列出。"),
    CellShare("真值行内占比","比例","该单元计数 ÷ 该真值类别的样本数。"),
    Precision("精确率","比例","正确预测为该类的数量 ÷ 预测为该类的总数。没有预测时无分母。"),
    Recall("召回率","比例","正确检出该类的数量 ÷ 真值为该类的总数。"),
    F1("F1","分值","两倍正确检出数 ÷ 该类的真值样本数与预测样本数之和。"),
    Accuracy("整体准确率","比例","正确数 ÷ 全部对齐样本数。待定样本也在分母中，各单元重复列出。"),
    DecidedAccuracy("已判准确率","比例","正确数 ÷ 有判定的样本数。请同时报告判定覆盖率。"),
    DecisionCoverage("判定覆盖率","比例","有判定的样本数 ÷ 全部对齐样本数。"),
    Evaluated("对齐样本数","个对象","实际参与评价的对象总数。各单元重复列出。"),
    FalsePositive("假阳性率","比例","误报正类数 ÷ 实际负类数。同分样本一起进入。"),
    Auc("ROC 曲线下面积","面积","固定正类在所有阈值下的 ROC 面积。每个阈值重复列出整条曲线的面积。"),
    Ap("平均精确率","分值","各阈值精确率按召回率增量加权求和。各点重复列出整条曲线的结果。"),
    MappedWeight("映射权重","原列单位","按所选的重复项策略生成。核对映射的原始列和合并方式后再比较。"),
    Contributors("来源行数","行","对当前记录有贡献的输入行数，同一文档可能贡献多行。"),
    Records("记录数","行","分组中的输入记录数。同一文档多行时不等于文档数。"),
}

impl Metric {
    pub fn explanation(self) -> String {
        let m = self.meaning();
        format!("{}（{}）· {}", m.label, m.unit, m.definition)
    }
}

/// Only a known producer may provide defaults. A CSV or plugin that happens
/// to have a field called 'score' or 'tf' must never acquire this metadata.
pub fn builtin(key: &str, column: &str) -> Option<Metric> {
    let table = key
        .rsplit_once("__")
        .filter(|(_, n)| !n.starts_with(['+', '0']) && n.parse::<usize>().is_ok_and(|k| k > 1))
        .map_or(key, |(base, _)| base);
    use Metric::*;
    Some(match (table, column) {
        ("network_plot", "source_degree" | "target_degree") => NetworkDegree,
        ("network_plot", "source_x" | "source_y" | "target_x" | "target_y") => NetworkCoordinate,
        ("correlation_table", "coefficient") => Correlation,
        ("correlation_table", "paired_n") => Paired,
        ("correlation_table", "excluded_n") => PairExcluded,
        ("frequency_table", "tf") => Tf,
        ("frequency_table", "df") => Df,
        ("frequency_table", "ratio") => TokenShare,
        ("frequency_table", "avg_per_doc") => TfPerHit,
        ("frequency_table", "coverage_ratio") => Coverage,
        ("frequency_table", "word_length") => Length,
        ("frequency_table", "retained_tokens") => TotalTokens,
        ("frequency_table", "documents_in_scope") => TotalDocs,
        ("frequency_table", "first_year") => FirstYear,
        ("frequency_table", "last_year") => LastYear,
        ("term_document_table", "term_count_in_doc") => WithinDoc,
        ("term_document_table", "document_order") => DocumentOrder,
        ("term_year_table", "tf_in_year") => YearTf,
        ("term_year_table", "df_in_year") => YearDf,
        ("term_year_table", "ratio_in_year") => YearShare,
        ("cooccurrence_table", "cooccurrence_count") => Pair,
        ("cooccurrence_table", "document_support") => PairDocs,
        ("cooccurrence_table", "total_units") => Units,
        ("cooccurrence_table", "unit_support_a" | "unit_support_b") => SingleSupport,
        ("cooccurrence_table", "score") => PairScore,
        ("neighbor_pairs", "similarity") => NeighborCosine,
        ("neighbor_pairs", "neighbor_rank") => NeighborRank,
        ("neighbor_pairs", "reverse_rank") => ReverseRank,
        ("similarity_table", "similarity") => Similarity,
        ("selected_feature_terms", "score") => FeatureScore,
        ("keyword_result", "score") => MixedScore,
        ("document_keyword_rows", "score") => LocalScore,
        ("project_keyword_rows", "score") => GlobalScore,
        ("project_keyword_rows" | "keyword_result", "document_count") => KeywordSupport,
        (
            "document_keyword_rows"
            | "project_keyword_rows"
            | "keyword_result"
            | "selected_feature_terms",
            "rank",
        ) => Rank,
        (
            "clustering_result" | "keyword_cluster_result" | "matrix_members",
            "distance_to_centroid",
        ) => Distance,
        ("clustering_result" | "keyword_cluster_result" | "matrix_coordinates", "x" | "y") => {
            Coordinate
        }
        ("matrix_members", "distance_to_medoid") => MedoidDistance,
        ("matrix_members" | "provided_members", "group_size") => GroupSize,
        ("document_group_summary" | "institution_group_summary", "document_count") => {
            AssignedDocuments
        }
        ("document_group_summary", "average_cosine") => CenterCosine,
        ("institution_group_summary", "with_institution") => WithInstitution,
        ("institution_group_summary", "without_institution") => WithoutInstitution,
        ("institution_group_summary", "published_cells") => PublishedCells,
        ("institution_group_summary", "excluded_cells") => ExcludedCells,
        ("institution_group_summary", "total_credit") => AvailableCredit,
        ("institution_group_summary", "published_credit") => PublishedCredit,
        ("institution_members", "document_count") => GroupSupport,
        ("institution_members", "credited_documents") => GroupCredit,
        ("institution_members", "institution_credit") => InstitutionTotal,
        ("institution_members", "institution_share") => InstitutionShare,
        ("institution_members", "group_documents") => GroupPopulation,
        ("institution_members", "group_coverage") => GroupCoverage,
        ("partition_trials", "ari") | ("group_agreement", "adjusted_rand") => Agreement,
        ("semantic_embedding" | "term_space" | "vector_space", "dimensions") => Dimension,
        ("classification_cells", "count") => Cell,
        ("classification_cells", "support") => Support,
        ("classification_cells", "predicted_count") => Predicted,
        ("classification_cells", "row_share") => CellShare,
        ("classification_cells" | "classification_curve", "precision") => Precision,
        ("classification_cells" | "classification_curve", "recall")
        | ("classification_curve", "tpr") => Recall,
        ("classification_cells", "f1") => F1,
        ("classification_cells", "accuracy") => Accuracy,
        ("classification_cells", "accuracy_decided") => DecidedAccuracy,
        ("classification_cells", "coverage") => DecisionCoverage,
        ("classification_cells", "evaluated") => Evaluated,
        ("classification_curve", "fpr") => FalsePositive,
        ("classification_curve", "roc_auc") => Auc,
        ("classification_curve", "average_precision") => Ap,
        ("weighted_terms" | "term_ranking" | "term_cloud", "weight") => MappedWeight,
        ("weighted_terms" | "term_ranking" | "term_cloud" | "term_set_rows", "source_count") => {
            Contributors
        }
        _ => return None,
    })
}
pub fn known(key: &str, columns: &[String]) -> Measures {
    columns
        .iter()
        .filter_map(|field| builtin(key, field).map(|m| (field.clone(), m)))
        .collect()
}

/// Recover saved identifiers individually so an unknown future metric does not
/// erase valid descriptions for the other columns. Values are never executable.
pub fn archived(a: &serde_json::Value) -> Measures {
    let table = a["result_key"].as_str().unwrap_or_default();
    a["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let name = c.as_str()?;
            let metric = if a["metric_codes"].is_object() {
                serde_json::from_value(a["metric_codes"][name].clone()).ok()
            } else {
                builtin(table, name)
            };
            Some((name.to_owned(), metric?))
        })
        .collect()
}
