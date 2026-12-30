//! Read-only suggestions for a submitted question. Keep F2's catalog, order,
//! and typed parameter proposals. Dispatch still belongs to the chosen goal.
use super::{Entry, Section, Target, guide_entries, guided_matches, intent};
use crate::{
    Studio, Workspace,
    coach::{Goal, Prefill, tasks::Task},
};

impl Studio {
    pub(crate) fn orb_suggestions(&self, query: &str) -> Vec<Goal> {
        if query.trim().is_empty() {
            return Vec::new();
        }
        suggestions(&guide_entries(self, Section::All), &self.ws, query)
    }

    // Explanations and the picker must agree about what is a request to
    // change a local preference. Do not build the catalog to classify it.
    pub(crate) fn orb_preference(query: &str) -> Option<(Task, Option<&str>)> {
        let (name, value) = request(query);
        Some((preference(control_name(name))?, value))
    }
}

// Strip only conversational prefixes. Never edit a value or remove words
// inside a node name, a negative request, or a question about topic models.
fn subject(mut name: &str) -> &str {
    while let Some(rest) = [
        "请问",
        "请你",
        "请",
        "可以",
        "能不能",
        "能否",
        "带我去",
        "带我",
        "帮我",
        "我想要",
        "我想",
        "我要",
        "怎么",
        "怎样",
        "如何",
    ]
    .into_iter()
    .find_map(|word| name.strip_prefix(word))
    {
        name = rest.trim_start();
    }
    name.trim_end_matches(['吗', '呢']).trim_end()
}

fn request(query: &str) -> (&str, Option<&str>) {
    let text = query
        .trim()
        .trim_end_matches(['？', '?', '。', '！', '!'])
        .trim();
    if let Some((head, value)) = intent::setting(text) {
        let name = subject(head).trim_start_matches(['把', '将']).trim_start();
        return (name, Some(value));
    }
    let name = subject(text);
    // "设置线程数为 8" has the verb before the field. Limit this syntax to
    // known preferences, never infer a graph assignment from a single 为.
    if let Some((key, value)) = name.strip_prefix("设置").and_then(|s| s.split_once('为'))
        && !value.trim().is_empty()
        && preference(key.trim()).is_some()
    {
        return (key.trim(), Some(value.trim()));
    }
    (name, None)
}

fn preference(noun: &str) -> Option<Task> {
    Some(match noun {
        "主题" | "界面主题" | "外观主题" => Task::Theme,
        "液态玻璃" | "流动玻璃" | "窗口材质" | "云母" | "纯色" => Task::Material,
        "动效" | "界面动效" => Task::Motion,
        "线程" | "线程数" | "计算线程数" | "线程限制" | "本机计算线程数" => {
            Task::Threads
        }
        "内存预留" | "预留内存" | "给系统预留的内存" => Task::ReserveMemory,
        _ if intent::backend_setting(noun) => Task::InferenceBackend,
        _ => return None,
    })
}

fn control_name(name: &str) -> &str {
    let name = [
        "怎么设置",
        "怎样设置",
        "如何设置",
        "在哪里设置",
        "在哪设置",
        "在哪里",
        "在哪",
    ]
    .into_iter()
    .find_map(|suffix| name.strip_suffix(suffix))
    .unwrap_or(name)
    .trim_end();
    [
        "打开",
        "查看",
        "进入",
        "切换到",
        "切换",
        "调整",
        "修改",
        "更改",
        "设置",
    ]
    .into_iter()
    .find_map(|verb| name.strip_prefix(verb))
    .unwrap_or(name)
    .trim_start()
}

fn shortcut(name: &str) -> Option<Task> {
    // The instructions for Run also mention “运行记录”, which on its own is
    // a history lookup. Only a direct request should suggest starting a run.
    if name.eq_ignore_ascii_case("F5")
        || matches!(name, "开始计算" | "运行示例" | "运行" | "跑一遍")
        || ["运行", "执行", "跑一遍"].into_iter().any(|verb| {
            name.strip_prefix(verb).is_some_and(|rest| {
                let rest = rest.trim();
                let flow = ["这个", "整个", "我的", "当前"]
                    .into_iter()
                    .find_map(|prefix| rest.strip_prefix(prefix))
                    .unwrap_or(rest);
                matches!(flow, "流程" | "工作流")
            })
        })
    {
        return Some(Task::Run);
    }
    match control_name(name) {
        "资源监控" | "性能监控" => Some(Task::Monitor),
        "模型中心" | "本机模型" | "模型清单" => Some(Task::RefreshModels),
        noun => preference(noun),
    }
}

// A mention in another command's help or a page name is not a request to
// delete, overwrite, install, confirm, or reset anything.
fn requested(task: Task, name: &str) -> bool {
    use Task::*;
    if task.title() == name {
        return true;
    }
    !matches!(
        task,
        Run | RunExperiment
            | DeleteProject
            | DeleteDocument
            | DeleteView
            | DeleteEntry
            | DeleteNode
            | Discard
            | ConfirmImport
            | CancelImport
            | AcceptReview
            | RejectReview
            | ToggleSheet
            | PluginToggle
            | InstallPlugin
            | RemoveUserModel
            | RepairModel
            | Accelerator
            | OfflineAccelerator
            | OfflineModel
            | ResetModelFolder
            | ResetReserve
    )
}

fn suggestions(entries: &[Entry], ws: &Workspace, query: &str) -> Vec<Goal> {
    let (name, assignment) = request(query);
    if name.is_empty() {
        return Vec::new();
    }
    let action = shortcut(name).filter(|task| *task != Task::Run || assignment.is_none());
    let search = match action {
        Some(task) => task.title(),
        None => name,
    };
    let mut result = Vec::new();
    for i in guided_matches(entries, search, true) {
        let mut goal = match &entries[i].target {
            Target::Course(track) => Goal::Path(*track),
            Target::Coach(Goal::Action(task)) if !requested(*task, search) => continue,
            Target::Coach(goal) => goal.clone(),
            _ => continue,
        };
        if let Some(task) = action {
            if goal == Goal::Action(task) {
                return vec![goal];
            }
            continue;
        }
        if let Some(value) = assignment {
            let Goal::Parameter(kind, key, requested) = &mut goal else {
                continue;
            };
            let Some(def) = ws.definition(kind) else {
                continue;
            };
            let Some(param) = def.parameter(key) else {
                continue;
            };
            *requested = Prefill::resolve(kind, param, value)
                .filter(|v| def.value(key, v.value(), &param.default_value).is_ok());
        }
        if !result.contains(&goal) {
            result.push(goal);
        }
        if result.len() == 4 {
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{Entry, Goal, Prefill, Target, Task, Workspace, guided_matches, suggestions};
    use crate::{
        Page,
        coach::{Track, tasks::TASKS},
        workflow::{CatalogEntry, Param},
    };
    use serde_json::json;

    fn actions() -> Vec<Entry> {
        TASKS
            .iter()
            .map(|&task| {
                Entry::new(
                    Target::Coach(Goal::Action(task)),
                    task.page(),
                    "操作",
                    task.title(),
                    task.page().label(),
                    &format!("{} {}", task.aliases(), task.how()),
                )
            })
            .collect()
    }

    #[test]
    fn questions_rank_existing_controls_and_preserve_finder_intents() {
        let entries = actions();
        let ws = Workspace::default();
        for (query, action) in [
            ("带我去设置主题", Task::Theme),
            ("帮我设置线程数", Task::Threads),
            ("怎样设置线程数？", Task::Threads),
            ("计算线程数在哪设置", Task::Threads),
            ("设置计算线程数为 8", Task::Threads),
            ("打开模型中心", Task::RefreshModels),
            ("带我去切换液态玻璃", Task::Material),
            ("设置内存预留", Task::ReserveMemory),
            ("怎么设置内存预留？", Task::ReserveMemory),
            ("预留内存在哪里设置", Task::ReserveMemory),
            ("请帮我把预留内存设置为 4 GiB", Task::ReserveMemory),
            ("请问怎么把标题和摘要拼成正文？", Task::Mapping),
            ("运行工作流", Task::Run),
        ] {
            assert_eq!(
                suggestions(&entries, &ws, query).first(),
                Some(&Goal::Action(action)),
                "{query}"
            );
        }
        assert!(!suggestions(&entries, &ws, "主题模型").contains(&Goal::Action(Task::Theme)));
    }

    #[test]
    fn unqualified_engine_queries_locate_settings_without_editing_a_node() {
        let mut entries = actions();
        let ws = Workspace::default();
        let field = Goal::Parameter("semantic_embedding".into(), "backend".into(), None);
        entries.push(Entry::new(
            Target::Coach(field.clone()),
            Page::Workflow,
            "改参数",
            "推理引擎",
            "文本向量",
            "semantic_embedding backend",
        ));
        let first = |q: &str| {
            let found = guided_matches(&entries, q, true);
            entries[found[0]].target.clone()
        };
        let setting = Goal::Action(Task::InferenceBackend);
        for q in [
            "运算引擎",
            "计算引擎",
            "切换引擎",
            "推理引擎",
            "推理后端",
            "GPU",
            "Vulkan",
            "在哪儿切换运算引擎啊",
            "把推理后端设为 Vulkan",
        ] {
            assert_eq!(first(q), Target::Coach(setting.clone()), "{q}");
            assert_eq!(
                suggestions(&entries, &ws, q),
                std::slice::from_ref(&setting),
                "{q}"
            );
        }
        for q in ["文本向量 推理引擎", "semantic_embedding backend"] {
            assert_eq!(first(q), Target::Coach(field.clone()), "{q}");
            assert_eq!(
                suggestions(&entries, &ws, q),
                std::slice::from_ref(&field),
                "{q}"
            );
        }
        for (q, action) in [
            ("语义分析", Task::Semantic),
            ("CLI 计算引擎", Task::HowCompute),
            ("安装可选推理加速包", Task::Accelerator),
        ] {
            assert_eq!(first(q), Target::Coach(Goal::Action(action)), "{q}");
        }
    }

    #[test]
    fn assignments_are_checked_against_the_current_node() {
        let field = Param {
            param_id: "min_term_frequency".into(),
            label: "最小词频".into(),
            kind: "number".into(),
            default_value: json!(1),
            options: vec![],
            description: String::new(),
        };
        let key = field.param_id.clone();
        let kind = "filter_terms".to_owned();
        let goal = |value| Goal::Parameter(kind.clone(), key.clone(), value);
        let entries = [Entry::new(
            Target::Coach(goal(None)),
            Page::Workflow,
            "改参数",
            &field.label,
            "过滤词项",
            &key,
        )];
        let mut ws = Workspace::default();
        ws.node_definitions.to_mut().push(CatalogEntry {
            kind: kind.clone(),
            params: vec![field],
            ui: json!({"layout":[{"config_key":key,"min":1,"step":1}]}),
            ..Default::default()
        });
        let query = "帮我把最低词频设置为 3";
        assert_eq!(
            suggestions(&entries, &ws, query),
            [goal(Some(Prefill::Number("3".into())))]
        );
        for bad in [
            "最小词频=0",
            "最小词频=2.5",
            "最低词频设置为 3 并运行工作流",
        ] {
            assert_eq!(suggestions(&entries, &ws, bad), [goal(None)]);
        }
        assert!(suggestions(&entries, &Workspace::default(), query).is_empty());
    }

    #[test]
    fn courses_nodes_and_actions_are_distinct_and_bounded() {
        let course = Track::Personal;
        let entries = [
            Target::Resume,
            Target::Course(course),
            Target::Course(course),
            Target::Coach(Goal::Add("tokenize".into())),
            Target::Coach(Goal::Action(Task::Quick)),
            Target::Coach(Goal::Action(Task::Mapping)),
            Target::Coach(Goal::Action(Task::Guide)),
        ]
        .map(|target| Entry::new(target, Page::Corpus, "跟着做", "动手试试", "", ""));
        let ws = Workspace::default();
        assert_eq!(
            suggestions(&entries, &ws, "用我自己的数据").first(),
            Some(&Goal::Path(course))
        );
        assert_eq!(
            suggestions(&entries, &ws, "动手试试"),
            [
                Goal::Path(course),
                Goal::Add("tokenize".into()),
                Goal::Action(Task::Quick),
                Goal::Action(Task::Mapping)
            ]
        );
    }

    #[test]
    fn broad_or_negative_requests_never_promote_destructive_commands() {
        let entries = actions();
        let ws = Workspace::default();
        for q in ["", "怎么", "帮我？", "不想运行工作流", "不要运行工作流"] {
            assert!(suggestions(&entries, &ws, q).is_empty(), "{q}");
        }
        for (q, action) in [
            ("删除", Task::DeleteDocument),
            ("清空", Task::DeleteProject),
            ("安装", Task::InstallPlugin),
            ("卸载模型", Task::RemoveUserModel),
            ("放弃", Task::Discard),
            ("确认导入", Task::ConfirmImport),
            ("模型中心", Task::RepairModel),
            ("当前项目", Task::DeleteProject),
            ("运行记录", Task::Run),
            ("运行工作流失败了", Task::Run),
            ("怎样取消运行工作流", Task::Run),
            ("预留多少内存合适", Task::ReserveMemory),
            ("不要帮我调整线程数", Task::Threads),
        ] {
            assert!(
                !suggestions(&entries, &ws, q).contains(&Goal::Action(action)),
                "{q}"
            );
        }
    }
}
