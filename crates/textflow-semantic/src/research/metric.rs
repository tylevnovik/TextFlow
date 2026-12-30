//! One measure can be computed independently from a document matrix.
//! Column names are available before any matching records exist.
use super::{Check, Options, Output, Record, Result};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Metric {
    Novelty,
    Transfer,
    Routes,
    Convergence,
    Disciplines,
    Institutions,
    Gaps,
    Emerging,
    Drift,
}
impl Metric {
    pub const ALL: [Self; 9] = [
        Self::Novelty,
        Self::Transfer,
        Self::Routes,
        Self::Convergence,
        Self::Disciplines,
        Self::Institutions,
        Self::Gaps,
        Self::Emerging,
        Self::Drift,
    ];

    pub fn find(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == key)
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Novelty => "research_novelty",
            Self::Transfer => "research_transfer",
            Self::Routes => "research_routes",
            Self::Convergence => "research_convergence",
            Self::Disciplines => "research_disciplines",
            Self::Institutions => "research_institutions",
            Self::Gaps => "research_gaps",
            Self::Emerging => "research_emerging",
            Self::Drift => "research_drift",
        }
    }
    pub fn columns(self) -> &'static [&'static str] {
        match self {
            Self::Novelty => &[
                "doc_id",
                "title",
                "year",
                "prior_count",
                "earliest_year",
                "matched_doc_id",
                "matched_year",
                "similarity",
                "novelty",
                "horizon_capped",
                "status",
            ],
            Self::Transfer | Self::Routes => &[
                "source_doc_id",
                "source_title",
                "source_year",
                "source_topic_id",
                "target_doc_id",
                "target_title",
                "target_year",
                "target_topic_id",
                "year_gap",
                "rank",
                "similarity",
                "prior_count",
                "horizon_capped",
            ],
            Self::Convergence => &[
                "doc_id",
                "title",
                "year",
                "source_doc_a",
                "source_doc_b",
                "source_year_a",
                "source_year_b",
                "topic_a",
                "topic_b",
                "similarity_a",
                "similarity_b",
                "bridge_similarity",
                "source_distance",
                "prior_count",
                "horizon_capped",
            ],
            Self::Disciplines => &[
                "source",
                "target",
                "source_documents",
                "target_documents",
                "source_doc_id",
                "target_doc_id",
                "source_mass",
                "target_mass",
                "source_rank",
                "target_rank",
                "similarity",
                "distance",
                "weighted_distance_contribution",
            ],
            Self::Institutions => &[
                "source",
                "target",
                "source_documents",
                "target_documents",
                "source_doc_id",
                "target_doc_id",
                "source_mass",
                "target_mass",
                "source_rank",
                "target_rank",
                "similarity",
                "distance",
                "topic_overlap",
            ],
            Self::Gaps => &[
                "topic_id",
                "papers",
                "patents",
                "total_papers",
                "total_patents",
                "paper_share",
                "patent_share",
                "gap_pp",
                "expected_patents",
                "paper_doc_id",
                "patent_doc_id",
            ],
            Self::Emerging => &[
                "topic_id",
                "year",
                "documents",
                "prior_documents",
                "total_documents",
                "prior_total",
                "share",
                "prior_share",
                "baseline_from",
                "baseline_to",
                "change_pp",
                "new_topic",
                "doc_id",
            ],
            Self::Drift => &[
                "topic_id",
                "source_year",
                "target_year",
                "year_gap",
                "source_documents",
                "target_documents",
                "source_doc_id",
                "target_doc_id",
                "similarity",
                "drift",
            ],
        }
    }
    pub fn needs_groups(self) -> bool {
        matches!(self, Self::Convergence | Self::Gaps | Self::Emerging)
    }
    pub fn accepts_groups(self) -> bool {
        !matches!(self, Self::Disciplines | Self::Novelty)
    }
    pub fn accepts_top_k(self) -> bool {
        matches!(
            self,
            Self::Transfer | Self::Disciplines | Self::Institutions
        )
    }
    pub fn needs_year(self) -> bool {
        !matches!(self, Self::Gaps | Self::Institutions | Self::Disciplines)
    }
    pub fn needs_kind(self) -> bool {
        matches!(
            self,
            Self::Transfer | Self::Routes | Self::Convergence | Self::Gaps
        )
    }
    pub fn history(self) -> bool {
        matches!(
            self,
            Self::Novelty | Self::Transfer | Self::Routes | Self::Convergence
        )
    }
    /// Uses only the supplied grouping. An unassigned row stays unassigned.
    pub fn analyze(
        self,
        records: &[Record<'_>],
        options: &Options,
        check: &Check<'_>,
    ) -> Result<Output> {
        super::selected(records, options, Some(self), check, &mut |_, _| {})
    }
}
