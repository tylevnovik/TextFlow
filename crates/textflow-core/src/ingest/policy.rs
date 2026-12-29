//! User-facing import policy shared by preview, persistence and ingestion.
use crate::model::{field, rows};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DedupMode {
    /// Legacy import behavior. First matching body or occupied ID wins.
    #[default]
    Text,
    Id,
    Rows,
}

impl DedupMode {
    pub const ALL: [Self; 3] = [Self::Text, Self::Id, Self::Rows];

    pub fn key(self) -> &'static str {
        match self {
            Self::Text => "raw_hash",
            Self::Id => "doc_id",
            Self::Rows => "none",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "按正文去重",
            Self::Id => "按编号去重",
            Self::Rows => "保留独立行",
        }
    }

    pub fn of(template: &Value) -> Self {
        match field(&template["dedupe_rules"], "key") {
            "doc_id" => Self::Id,
            "none" => Self::Rows,
            _ => Self::Text,
        }
    }

    pub fn apply(self, template: &mut Value) {
        if !template["dedupe_rules"].is_object() {
            template["dedupe_rules"] = json!({});
        }
        template["dedupe_rules"]["key"] = self.key().into();
    }
}

// Suggestions are opt-in. Keep IDs and metadata separate from the text,
// and leave unrecognized columns (e.g. ratings) as source metadata.
const HEADERS: &[(&str, &[&str])] = &[
    (
        "doc_id",
        &[
            "doc_id",
            "id",
            "document_id",
            "文档编号",
            "记录编号",
            "答卷编号",
            "编号",
            "文献编号",
            "序号",
        ],
    ),
    (
        "title",
        &["title", "标题", "题名", "篇名", "论文题目", "文章标题"],
    ),
    (
        "raw_text",
        &[
            "评价内容",
            "评论内容",
            "反馈内容",
            "意见建议",
            "回答内容",
            "正文",
            "文本内容",
            "文本",
            "摘要",
            "中文摘要",
            "内容",
            "评价",
            "评论",
            "反馈",
            "回答",
            "raw_text",
            "text",
            "abstract",
            "content",
            "body",
            "review",
            "comment",
            "summary",
        ],
    ),
    (
        "year",
        &[
            "year",
            "年份",
            "年",
            "出版年",
            "发表年份",
            "日期",
            "提交时间",
            "发布时间",
            "发表日期",
            "创建时间",
        ],
    ),
    (
        "institution",
        &[
            "institution",
            "机构",
            "单位",
            "作者单位",
            "门店",
            "店名",
            "门店名称",
            "店铺",
            "学校",
            "组织",
        ],
    ),
    ("author", &["author", "作者", "署名"]),
    ("source", &["source", "来源", "期刊", "期刊名称", "出处"]),
    (
        "category_or_tag",
        &["category_or_tag", "分类", "类别", "标签"],
    ),
    (
        "country_or_region",
        &["country_or_region", "国家", "地区", "国家或地区"],
    ),
    ("keyword_field", &["keyword_field", "关键词", "关键字"]),
];

/// Offer a concrete, editable mapping. Preserve custom required fields,
/// existing matches and the order/delimiter of the user's other rules.
/// An unrecognized prose column may be suggested, never silently applied.
pub fn suggested_mapping(template: &Value, sample: &Value) -> Option<Value> {
    if !template.is_object() {
        return None;
    }
    let fields = rows(&sample["fields"])
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let find = |key: &str| {
        fields
            .iter()
            .copied()
            .find(|s| s.trim().eq_ignore_ascii_case(key.trim()))
    };
    let mut next = template.clone();
    let mut rules = rows(&template["field_mappings"]).to_vec();
    let mut body = Vec::new();
    for &(target, names) in HEADERS {
        let existing = rules.iter_mut().find(|r| r["target_field"] == target);
        if target == "title"
            && existing.is_none()
            && template["text_build"]["implicit_title"] == false
        {
            continue;
        }
        let matched = existing.as_deref().and_then(|r| {
            find(field(r, "source_field")).or_else(|| {
                rows(&r["aliases"])
                    .iter()
                    .filter_map(Value::as_str)
                    .find_map(find)
            })
        });
        let mut chosen = matched.or_else(|| names.iter().find_map(|name| find(name)));
        if target == "raw_text" && chosen.is_none() {
            // Prefer longer prose among unknown columns. Exclude common
            // metadata, filenames and empty cells even when every row is short.
            chosen = fields
                .iter()
                .copied()
                .filter(|k| {
                    !HEADERS
                        .iter()
                        .flat_map(|(_, keys)| *keys)
                        .chain(
                            [
                                "file_name",
                                "filename",
                                "文件名",
                                "客服回复",
                                "打分",
                                "评分",
                                "电话",
                                "手机号",
                                "邮箱",
                                "时间",
                                "地址",
                            ]
                            .iter(),
                        )
                        .any(|name| k.trim().eq_ignore_ascii_case(name))
                })
                .filter_map(|k| {
                    let len = rows(&sample["examples"])
                        .iter()
                        .map(|ex| field(&ex["source"], k).trim().chars().take(300).count())
                        .max()
                        .unwrap_or(0);
                    (len >= 4).then_some((len, k))
                })
                .max_by_key(|v| v.0)
                .map(|(_, k)| k);
        }
        let Some(key) = chosen else { continue };
        if matches!(target, "raw_text" | "title") && !body.contains(&key) {
            body.push(key);
        }
        if matched.is_none() {
            if let Some(r) = existing {
                r["source_field"] = key.into();
                r["aliases"] = json!([]);
            } else {
                rules.push(
                    json!({"target_field":target,"source_field":key,"aliases":[],"required":false}),
                );
            }
        }
    }
    if body.is_empty() {
        return None;
    }
    next["field_mappings"] = rules.into();
    let fields = body.into_iter().map(Value::from).collect::<Vec<_>>();
    super::set_body(&mut next, fields.clone(), fields);
    (next != *template).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn survey_fields_keep_rating_out_of_the_body() {
        let t = json!({"field_mappings":[{"source_field":"abstract","target_field":"raw_text","required":true,"aliases":["text"]}],
            "text_build":{"delimiter":" | "},"dedupe_rules":{"key":"none"}});
        let next = suggested_mapping(
            &t,
            &json!({"fields":["编号","门店","提交时间","评价内容","打分","客服回复"]}),
        )
        .unwrap();
        assert_eq!(next["text_build"]["fields"], json!(["评价内容"]));
        assert_eq!(next["text_build"]["source_columns"], json!(["评价内容"]));
        assert_eq!(next["text_build"]["delimiter"], " | ");
        assert_eq!(next["field_mappings"][0]["required"], true);
        assert_eq!(next["field_mappings"][0]["aliases"], json!([]));
        assert_eq!(DedupMode::of(&next), DedupMode::Rows);
        assert!(
            suggested_mapping(
                &next,
                &json!({"fields":["编号","门店","提交时间","评价内容"]})
            )
            .is_none()
        );
    }
    #[test]
    fn prose_only_excludes_filenames_and_privileged_metadata() {
        let sample = json!({"fields":["file_name","电话","打分","体验如何"],"examples":[{"source":{
            "file_name":"非正文的很长的一个文件名.txt","电话":"13800000000","打分":"100分","体验如何":"我很喜欢"}}]});
        let suggested = suggested_mapping(&json!({}), &sample).unwrap();
        assert_eq!(suggested["text_build"]["fields"], json!(["体验如何"]));
        assert!(suggested_mapping(&json!({}), &json!({"fields":["file_name"],"examples":[{"source":{"file_name":"好长的文件名"}}]})).is_none());
    }
}
