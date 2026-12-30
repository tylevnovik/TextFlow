//! Document operators are not post-analysis table views: their output can
//! feed the normal preprocessing and tokenization pipeline.
use serde_json::{Value, json};
pub const DOCUMENT_NODES: &[(&str, &str)] = &[
    ("select_partition", "按分组回选语料"),
    ("document_metadata", "提取文档字段"),
];

pub(crate) fn definitions() -> impl Iterator<Item = Value> {
    DOCUMENT_NODES.iter().map(|&(kind,title)|match kind {
        "document_metadata"=>json!({
            "type":kind,"title":title,"category":"analysis",
            "description":"从相连语料提取一行一篇的字段表，保留分支中已经整理过的值。可用来连接外表，或按已有的文档分组做统计。",
            "inputs":[{"port_id":"corpus_in","port_type":"CorpusTable","label":"此步语料"}],
            "outputs":[{"port_id":"document_fields","port_type":"ViewRows","label":"文档字段表"}],
            "params":[{"param_id":"fields_text","label":"提取哪些字段","kind":"string","default_value":"year,institution,source",
            "description":"每行一个字段，也可用逗号分隔。可添加分组写入的新字段。文档编号始终保留，留空只提取编号。"}],
            "runtime":{"step_id":"analysis","executor":"analysis.document_metadata","cacheable":true,"previewable":true},
            "graph":{"size":{"w":320,"h":214},"toolbox_order":282},
            "ui":{"schema_version":"1.0","layout":[{"config_key":"fields_text","label":"提取哪些字段","widget":"textarea"}]}
        }),
        _=>json!({
        "type":kind,"title":title,"category":"analysis",
        "description":"接入文档分配表或时间分桶表。按文档编号回到分组前的同一路语料，依原顺序取出指定组，或给文档增加分组字段。不会修改项目原文。",
        "inputs":[{"port_id":"assignment_in","port_type":"AnyTable","label":"分组或时间分桶表"}],
        "outputs":[{"port_id":"selected_corpus","port_type":"CorpusTable","label":"回选后语料"}],
        "params":[
            {"param_id":"mode","label":"怎样使用分组","kind":"enum","default_value":"select",
             "description":"回选只保留对应组。写入字段会保留所有文档，未分组的字段为空。",
             "options":[{"value":"select","label":"只保留指定组"},{"value":"annotate","label":"把分组写入新字段"}]},
            {"param_id":"labels_text","label":"保留的组名","kind":"string","default_value":"",
             "description":"每行一个组名，如 train、test 或 2021-2025。按分配表中的完整名称匹配。没有匹配项时返回空语料。"},
            {"param_id":"partition_field","label":"新的字段名","kind":"string","default_value":"partition",
             "description":"可供后续筛选和比较使用。名称不能与原有字段重复。"}
        ],
        "runtime":{"step_id":"analysis","executor":"analysis.select_partition","cacheable":true,"previewable":true},
        "graph":{"size":{"w":320,"h":214},"toolbox_order":281},
        "ui":{"schema_version":"1.0","layout":[
            {"config_key":"mode","label":"怎样使用分组","widget":"select"},
            {"config_key":"labels_text","label":"保留的组名","widget":"textarea"},
            {"config_key":"partition_field","label":"新的字段名","widget":"text"}
        ]}
    })})
}
