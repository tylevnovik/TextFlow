//! Post-preparation controls shared by standalone requests and the graph compiler.
//! The binding list is an allow-list. A node cannot change its siblings' tuning.
//! Default requests keep their original wire representation and cache keys.
use crate::Algorithm;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrequencySort {
    Total,
    Coverage,
    Average,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairScore {
    LogCount,
    Count,
    Share,
    Pmi,
    Npmi,
    Llr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairUnit {
    Window,
    Sentence,
    Document,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstitutionCounting {
    Whole,
    First,
    Full,
    Fractional,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeSource {
    Count,
    Score,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathDistance {
    Raw,
    Inverse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeatureRanking {
    Tfidf,
    Coverage,
    Mean,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorWeight {
    Tfidf,
    Binary,
    Sqrt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvaluationDistance {
    Euclidean,
    Manhattan,
    Cosine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvaluationSpace {
    Projection,
    Tfidf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectScoring {
    Coverage,
    Mean,
    Maximum,
    Documents,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkMetric {
    Jaccard,
    Dice,
    Overlap,
}

macro_rules! controls {
    ($($node:literal { $($key:ident: $ty:ty = $default:expr,)+ })+) => {
        #[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
        #[serde(default,deny_unknown_fields)]
        pub struct AnalysisTuning {
            $($(pub $key: $ty,)+)+
        }

        impl Default for AnalysisTuning {
            fn default() -> Self {
                Self { $($($key: $default,)+)+ }
            }
        }

        impl AnalysisTuning {
            pub fn from_nodes<'a>(read: impl Fn(&str)->&'a Value) -> Result<Self> {
                Self::from_active_nodes(read,|_,_|true)
            }
            // Dormant settings belong to the editor, not the request. In
            // particular they do not invalidate unrelated analysis caches.
            pub fn from_active_nodes<'a>(read: impl Fn(&str)->&'a Value, enabled:impl Fn(&str,&str)->bool) -> Result<Self> {
                let mut result=Self::default();
                $(
                    let config=read($node);
                    $(
                        if let Some(value)=config.get(stringify!($key)) && enabled($node,stringify!($key)){
                            result.$key=serde_json::from_value(value.clone())
                                .with_context(||concat!($node,".",stringify!($key)," 参数无效"))?;
                        }
                    )+
                )+
                result.validate()?;
                Ok(result)
            }
            pub fn parameters(node:&str)->&'static [&'static str] {
                match node {
                    $($node => &[$(stringify!($key)),+],)+
                    _=>&[],
                }
            }
        }
    }
}
controls! {
    "frequency_statistics" {
        frequency_min_tf: usize = 1,
        frequency_min_df: usize = 1,
        frequency_sort: FrequencySort = FrequencySort::Total,
    }
    "term_document_analysis" {
        document_min_count: usize = 1,
        document_term_limit: usize = 0,
    }
    "term_year_analysis" {
        annual_min_tf: usize = 1,
        annual_min_df: usize = 1,
        annual_term_limit: usize = 0,
    }
    "cooccurrence_analysis" {
        cooccurrence_unit: PairUnit = PairUnit::Window,
        cross_sentence: bool = true,
        pair_min_docs: usize = 1,
        cooccurrence_score: PairScore = PairScore::LogCount,
        pair_limit: usize = 0,
    }
    "feature_term_selection" {
        feature_ranking: FeatureRanking = FeatureRanking::Tfidf,
    }
    "document_clustering" {
        document_weight: VectorWeight = VectorWeight::Tfidf,
        document_iterations: usize = 30,
        document_label_terms: usize = 3,
    }
    "keyword_clustering" {
        keyword_weight: VectorWeight = VectorWeight::Tfidf,
        keyword_iterations: usize = 30,
        keyword_label_terms: usize = 3,
    }
    "cluster_evaluation" {
        evaluation_space: EvaluationSpace = EvaluationSpace::Projection,
        evaluation_distance: EvaluationDistance = EvaluationDistance::Euclidean,
        silhouette_samples: usize = 0,
        cluster_breakdown: bool = true,
        evaluation_k_values: String = String::new(),
        stability_runs: usize = 0,
        evaluation_seed: u32 = 42,
    }
    "topic_modeling" {
        topic_seed: u32 = 42,
        nmf_iterations: usize = 240,
        lda_iterations: usize = 20,
        topic_quality_terms: usize = 10,
        topic_stability_runs: usize = 0,
        topic_label_rules: String = String::new(),
    }
    "institution_topic_analysis" {
        institution_topic_algorithm: Algorithm = Algorithm::Nmf,
        institution_topic_seed: u32 = 42,
        institution_nmf_iterations: usize = 240,
        institution_lda_iterations: usize = 20,
        institution_topic_counting: InstitutionCounting = InstitutionCounting::Whole,
        institution_topic_delimiters: String = ";；|、".into(),
        institution_topic_aliases: String = String::new(),
        institution_topic_by_year: bool = true,
        institution_topic_min_count: usize = 1,
    }
    "institution_keyword_analysis" {
        institution_keyword_counting: InstitutionCounting = InstitutionCounting::Whole,
        institution_keyword_delimiters: String = ";；|、".into(),
        institution_keyword_aliases: String = String::new(),
        institution_keyword_by_year: bool = true,
        institution_keyword_min_count: usize = 1,
    }
    "keyword_extraction" {
        keyword_min_chars: usize = 1,
        project_scoring: ProjectScoring = ProjectScoring::Coverage,
        project_min_docs: usize = 1,
        yake_include_title: bool = true,
        yake_include_keywords: bool = true,
        yake_max_words: usize = 3,
        rank_window: usize = 0,
        rank_damping: f64 = 0.85,
        rank_iterations: usize = 100,
        term_support: u32 = 2,
        nc_context_weight: f64 = 0.2,
    }
    "build_network" {
        edge_source: EdgeSource = EdgeSource::Count,
        binary_edges: bool = false,
    }
    "graph_metrics" {
        pagerank_damping: f64 = 0.85,
        pagerank_iterations: usize = 200,
        path_distance: PathDistance = PathDistance::Raw,
        unweighted_paths: bool = false,
    }
    "community_detection" {
        leiden_resolution: f64 = 1.0,
        leiden_seed: u32 = 42,
        leiden_restarts: usize = 3,
        community_min_size: usize = 1,
    }
    "main_path_analysis" {
        path_limit: usize = 0,
    }
    "link_prediction" {
        link_metric: LinkMetric = LinkMetric::Jaccard,
        link_min_common: usize = 0,
    }
    "technology_indicators" {
        recent_years: i64 = 3,
        baseline_years: i64 = 5,
    }
}

impl AnalysisTuning {
    /// Only the explicitly requested alternatives are refitted. Preserve the
    /// user's order and collapse repetitions including overlapping ranges.
    pub(crate) fn candidate_ks(&self) -> Result<Vec<usize>> {
        let mut ks = Vec::new();
        let parse = |s: &str| -> Result<usize> {
            let k = s
                .parse::<usize>()
                .context("候选 K 请填整数或范围，例如 3,4,5 或 2-6")?;
            ensure!((2..=32).contains(&k), "候选 K 应在 2 至 32 之间");
            Ok(k)
        };
        for token in self
            .evaluation_k_values
            .split(|c: char| c.is_whitespace() || ",，、;；".contains(c))
            .filter(|s| !s.is_empty())
        {
            let (lo, hi) = match token.split_once('-') {
                Some((a, b)) => (parse(a)?, parse(b)?),
                None => {
                    let k = parse(token)?;
                    (k, k)
                }
            };
            ensure!(lo <= hi, "候选 K 范围的起点不能大于终点");
            for k in lo..=hi {
                if !ks.contains(&k) {
                    ks.push(k);
                }
            }
        }
        ensure!(
            self.evaluation_k_values.trim().is_empty() || !ks.is_empty(),
            "请填写候选 K，或清空该项"
        );
        Ok(ks)
    }
    pub fn requires_sentences(&self) -> bool {
        self.cooccurrence_unit == PairUnit::Sentence
            || (self.cooccurrence_unit == PairUnit::Window && !self.cross_sentence)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        self.candidate_ks()?;
        ensure!(
            self.stability_runs <= 32,
            "聚类稳定性复算次数应在 0 至 32 之间"
        );
        ensure!(self.pair_min_docs > 0, "词对最少覆盖篇数须为正数");
        ensure!(
            (0.01..=100.0).contains(&self.leiden_resolution),
            "Leiden 分辨率应为 0.01 至 100"
        );
        ensure!(
            (1..=20).contains(&self.leiden_restarts),
            "Leiden 重复次数应为 1 至 20"
        );
        crate::institutions::Affiliations::keywords(self)?;
        crate::institutions::Affiliations::topics(self)?;
        ensure!(self.frequency_min_tf > 0, "最低总词频须为正数");
        ensure!(self.frequency_min_df > 0, "最少覆盖文档数须为正数");
        ensure!(self.document_min_count > 0, "篇内最少出现次数须为正数");
        ensure!(self.annual_min_tf > 0, "年内最低词频须为正数");
        ensure!(self.annual_min_df > 0, "年内最少覆盖篇数须为正数");
        ensure!(
            (1..=500).contains(&self.document_iterations),
            "最大迭代轮数应为 1 至 500"
        );
        ensure!(
            (1..=12).contains(&self.document_label_terms),
            "每组标签词数应为 1 至 12"
        );
        ensure!(
            (1..=500).contains(&self.keyword_iterations),
            "最大迭代轮数应为 1 至 500"
        );
        ensure!(
            (1..=12).contains(&self.keyword_label_terms),
            "每组标签词数应为 1 至 12"
        );
        ensure!(
            (1..=2000).contains(&self.nmf_iterations),
            "NMF 最大迭代轮数应为 1 至 2000"
        );
        ensure!(
            (1..=500).contains(&self.lda_iterations),
            "LDA 迭代轮数应为 1 至 500"
        );
        ensure!(
            (2..=32).contains(&self.topic_quality_terms),
            "主题评估的代表词数应为 2 至 32"
        );
        ensure!(
            self.topic_stability_runs <= 20,
            "主题稳定性复算次数应为 0 至 20"
        );
        crate::features::topics::validate_labels(&self.topic_label_rules)?;
        ensure!(
            (1..=2000).contains(&self.institution_nmf_iterations),
            "机构主题的 NMF 迭代上限须在 1 至 2000 之间"
        );
        ensure!(
            (1..=500).contains(&self.institution_lda_iterations),
            "机构主题的 LDA 迭代轮数须在 1 至 500 之间"
        );
        ensure!(self.institution_topic_min_count > 0, "最少关联篇数须为正数");
        ensure!(
            self.institution_keyword_min_count > 0,
            "最少关联篇数须为正数"
        );
        ensure!(
            (1..=256).contains(&self.keyword_min_chars),
            "候选词最短字符数应为 1 至 256"
        );
        ensure!(self.project_min_docs > 0, "项目词最少覆盖篇数须为正数");
        ensure!(
            (1..=3).contains(&self.yake_max_words),
            "YAKE 短语最多词数应为 1 至 3"
        );
        ensure!(
            (0..=64).contains(&self.rank_window),
            "词图窗口大小应为 0 至 64"
        );
        ensure!(
            (0.0..=0.99).contains(&self.rank_damping),
            "图排序阻尼系数应为 0 至 0.99"
        );
        ensure!(
            (1..=1000).contains(&self.rank_iterations),
            "图排序最多迭代轮数应为 1 至 1000"
        );
        ensure!(
            (1..=100).contains(&self.term_support),
            "短语内部最少重复次数应为 1 至 100"
        );
        ensure!(
            (0.0..=1.).contains(&self.nc_context_weight),
            "NC-Value 上下文权重应为 0 至 1"
        );
        ensure!(
            (0.0..=0.99).contains(&self.pagerank_damping),
            "PageRank 阻尼系数应为 0 至 0.99"
        );
        ensure!(
            (1..=2000).contains(&self.pagerank_iterations),
            "PageRank 最大迭代轮数应为 1 至 2000"
        );
        ensure!(self.community_min_size > 0, "最小社区规模须为正数");
        ensure!(
            (1..=100).contains(&self.recent_years),
            "近期窗口年数应为 1 至 100"
        );
        ensure!(
            (1..=100).contains(&self.baseline_years),
            "对照窗口年数应为 1 至 100"
        );
        ensure!(self.rank_window != 1, "词图窗口为 0（自动）或 2 至 64");
        Ok(())
    }
    pub(crate) fn keep_keyword(&self, term: &str) -> bool {
        self.keyword_min_chars <= 1
            || term
                .chars()
                .filter(|c| !c.is_whitespace())
                .nth(self.keyword_min_chars - 1)
                .is_some()
    }
}

#[cfg(test)]
#[path = "tuning/tests.rs"]
mod execution_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn graph_defaults_match_the_runtime_and_do_not_change_default_requests() -> Result<()> {
        let defs: Value =
            serde_json::from_str(include_str!("../../../resources/native-catalog.json"))?;
        let mut nodes = json!({});
        let expected = serde_json::to_value(AnalysisTuning::default())?;
        let mut seen = std::collections::HashSet::new();
        for node in defs["node_definitions"].as_array().unwrap() {
            let name = node["type"].as_str().unwrap();
            for &key in AnalysisTuning::parameters(name) {
                let p = node["params"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|p| p["param_id"] == key)
                    .unwrap_or_else(|| panic!("missing parameter {name}.{key}"));
                // JSON.stringify writes integral f64 values (e.g. 1.0) as 1.
                if expected[key].is_f64() {
                    assert_eq!(
                        expected[key].as_f64(),
                        p["default_value"].as_f64(),
                        "{name}.{key}"
                    );
                } else {
                    assert_eq!(expected[key], p["default_value"], "{name}.{key}");
                }
                nodes[name][key] = p["default_value"].clone();
                assert!(seen.insert(key));
            }
        }
        assert_eq!(expected.as_object().unwrap().len(), seen.len());
        assert_eq!(
            AnalysisTuning::from_nodes(|name| &nodes[name])?,
            AnalysisTuning::default()
        );
        assert!(
            serde_json::to_value(crate::Options::default())?
                .get("tuning")
                .is_none()
        );
        nodes["term_year_analysis"]["frequency_min_tf"] = json!(6);
        assert_eq!(
            AnalysisTuning::from_nodes(|name| &nodes[name])?.frequency_min_tf,
            1
        );
        nodes["keyword_extraction"]["rank_damping"] = json!(1.2);
        assert!(AnalysisTuning::from_nodes(|name| &nodes[name]).is_err());
        Ok(())
    }
}
