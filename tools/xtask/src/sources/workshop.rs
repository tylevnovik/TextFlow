use super::{clean_text, read_csv};
use crate::common::digest;
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use std::{
    collections::{HashMap, hash_map::Entry},
    fs,
    path::PathBuf,
    time::Duration,
};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

#[derive(clap::Args)]
pub struct WorkshopArgs {
    /// 从六个指定的政府网站读取原文
    #[arg(long, conflicts_with = "html_dir")]
    online: bool,
    /// 另与本地目录中的六份原始 HTML 比对
    html_dir: Option<PathBuf>,
}

struct Set {
    csv: &'static str,
    prefix: char,
    phrase: &'static str,
    hits: [usize; 2],
    sha256: &'static str,
    sources: &'static [Source],
}

struct Source {
    file: &'static str,
    url: &'static str,
    title: &'static str,
    agency: &'static str,
    date: &'static str,
    issue: &'static str,
    // Article numbers in CSV order. A suffix identifies a particular paragraph.
    select: &'static str,
}

const SETS: &[Set] = &[
    Set {
        csv: "transport.csv",
        prefix: 'T',
        phrase: "轨道交通",
        hits: [9, 12],
        sha256: "b2ab25f234bd2d32b98a8e94fa6ca6d73ee3a296c22b526dcfe226091146bae3",
        sources: &[
            Source {
                file: "t2018.html",
                url: "https://xxgk.mot.gov.cn/jigou/fgs/202006/t20200623_3307960.html",
                title: "城市轨道交通运营管理规定",
                agency: "交通运输部",
                date: "2018年5月21日",
                issue: "交通运输部令2018年第8号",
                select: "三 十八 二十三 二十四 二十五 二十六 二十八 三十九 四十七",
            },
            Source {
                file: "tpub.html",
                url: "https://www.mee.gov.cn/zcwj/gwywj/202410/t20241024_1090023.shtml",
                title: "城市公共交通条例",
                agency: "国务院",
                date: "2024年10月17日",
                issue: "国务院令第793号",
                select: "二 八 十五 十七 二十 二十一 二十三 二十六 三十.一",
            },
        ],
    },
    Set {
        csv: "batteries.csv",
        prefix: 'P',
        phrase: "综合利用",
        hits: [18, 20],
        sha256: "01670ce0f4158a63df7773bfc84c5089ac24f1ad0499e7076d61ac6c8d196266",
        sources: &[Source {
            file: "pb.html",
            url: "https://policy.mofcom.gov.cn/claw/clawContent.shtml?id=105536",
            title: "新能源汽车废旧动力电池回收和综合利用管理暂行办法",
            agency: "工业和信息化部、国家发展改革委、生态环境部、交通运输部、商务部、市场监管总局",
            date: "2025-12-31",
            issue: "市场监管总局令第73号",
            select: "五 二 四 六 八 十一 十二 十三.一 十六.一 十七.二 十八.一 十八.二 十九 二十 二十二 二十三 二十五.一 四十九",
        }],
    },
    Set {
        csv: "institutions.csv",
        prefix: 'R',
        phrase: "海绵城市",
        hits: [18, 37],
        sha256: "25b948e81b12fe8b30f5062c85e915c11a28ad682389435f92949075b941e413",
        sources: &[
            Source {
                file: "rh.html",
                url: "https://policy.mofcom.gov.cn/claw/clawContent.shtml?id=99350",
                title: "杭州市海绵城市建设管理办法",
                agency: "杭州市人民政府",
                date: "2023-08-24",
                issue: "杭州市人民政府令第339号",
                select: "二十五.一 二十七.一 十九 十一 十四 十七",
            },
            Source {
                file: "ra.html",
                url: "https://policy.mofcom.gov.cn/claw/clawContent.shtml?id=94652",
                title: "遂宁市海绵城市建设管理条例",
                agency: "遂宁市人民代表大会常务委员会",
                date: "2021-11-29",
                issue: "遂宁市第八届人民代表大会常务委员会公告第1号",
                select: "一 三 十一 十二 十九 二十四",
            },
            Source {
                file: "rp.html",
                url: "https://policy.mofcom.gov.cn/claw/clawContent.shtml?id=105477",
                title: "平凉市海绵城市建设管理条例",
                agency: "平凉市人民代表大会常务委员会",
                date: "2023-10-30",
                issue: "平凉市人民代表大会常务委员会公告第7号",
                select: "五 三 七 十五 十七 二十三",
            },
        ],
    },
];

type Articles = HashMap<String, Vec<String>>;

fn extract(source: &Source, html: &str) -> Result<Articles> {
    let tags = Regex::new(r"<[^>]+>")?;
    let plain = |raw: &str| {
        tags.replace_all(raw, "")
            .replace("&nbsp;", "\u{a0}")
            .trim()
            .to_owned()
    };
    let header = plain(html).replace(char::is_whitespace, "");
    for field in [source.title, source.issue, source.date] {
        ensure!(
            header.contains(field),
            "{} 缺少{field}，请复核来源版本",
            source.file
        );
    }
    let paragraphs = Regex::new(r"(?is)<p\b[^>]*>(.*?)</p>")?;
    let heading = Regex::new(r"(?s)^(第[一二三四五六七八九十]+条)\s*(.*)$")?;
    let chapter = Regex::new(r"^第[一二三四五六七八九十]+章")?;
    let mut articles = Articles::new();
    let mut current = None;
    for paragraph in paragraphs.captures_iter(html) {
        let text = plain(&paragraph[1]);
        if text.is_empty() {
            continue;
        }
        if let Some(parts) = heading.captures(&text) {
            let Entry::Vacant(entry) = articles.entry(parts[1].to_owned()) else {
                bail!("{} 条号重复 {}", source.file, &parts[1]);
            };
            current = Some(entry.insert(vec![parts[2].to_owned()]));
        } else if chapter.is_match(&text) {
            current = None;
        } else if let Some(lines) = &mut current {
            lines.push(text);
        }
    }
    Ok(articles)
}

enum Pages {
    Offline,
    Local(PathBuf),
    Online(Agent),
}

impl Pages {
    fn read(&self, source: &Source) -> Result<Option<Articles>> {
        let html = match self {
            Self::Offline => return Ok(None),
            Self::Local(dir) => {
                let path = dir.join(source.file);
                fs::read_to_string(&path).with_context(|| path.display().to_string())?
            }
            Self::Online(agent) => {
                let mut response = agent.get(source.url).call().context(source.url)?;
                ensure!(
                    response.status().is_success(),
                    "{} HTTP {}",
                    source.url,
                    response.status()
                );
                response.body_mut().read_to_string().context(source.url)?
            }
        };
        extract(source, &html).map(Some)
    }
}

fn check_set(set: &Set, pages: &Pages) -> Result<()> {
    let csv = read_csv(set.csv, "编号,标题,摘要,年份,机构", 18)?;
    let mut rows = csv.lines().enumerate().skip(1);
    let mut hits = [0, 0];
    for source in set.sources {
        let articles = pages.read(source)?;
        for selection in source.select.split_whitespace() {
            let (n, row) = rows.next().context("缺少条文")?;
            let id = format!("{}{n:02}", set.prefix);
            let (number, part) = selection.split_once('.').unwrap_or((selection, ""));
            let article = format!("第{number}条");
            let mut title = format!("《{}》{article}", source.title);
            if !part.is_empty() {
                title.push_str(&format!("第{part}款"));
            }
            let text = row
                .split(',')
                .nth(2)
                .with_context(|| format!("{id} 缺少摘要"))?;
            ensure!(
                clean_text(text) && text.len() > '。'.len_utf8() && text.ends_with('。'),
                "{id} 摘要格式有误"
            );
            if let Some(articles) = &articles {
                let lines = articles
                    .get(&article)
                    .with_context(|| format!("{title} 未找到"))?;
                ensure!((lines.len() == 1) == part.is_empty(), "{title} 请核对分款");
                let index = match part {
                    "" | "一" => 0,
                    "二" => 1,
                    _ => bail!("{title} 未知款次"),
                };
                ensure!(
                    lines.get(index).is_some_and(|line| line == text),
                    "{id} {title} 与原文不符"
                );
            }
            let expected = format!(
                "{id},{title},{text},{},{}",
                &source.date[..4],
                source.agency
            );
            ensure!(row == expected, "{id} {title} 字段不符");
            hits[0] += title.matches(set.phrase).count();
            hits[1] += text.matches(set.phrase).count();
        }
    }
    ensure!(rows.next().is_none(), "{} 有多余行", set.csv);
    ensure!(
        hits == set.hits,
        "{} 「{}」词频有变化，实际为 {hits:?}",
        set.csv,
        set.phrase
    );
    ensure!(digest(&csv) == set.sha256, "{} 的 SHA-256 不符", set.csv);
    let status = match pages {
        Pages::Offline => "18 行离线核验通过",
        _ => "18 行与原页一致",
    };
    println!("{} {status} {}", set.csv, set.sha256);
    Ok(())
}

pub fn verify(args: WorkshopArgs) -> Result<()> {
    let pages = if args.online {
        let config = Agent::config_builder()
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .https_only(true)
            .timeout_global(Some(Duration::from_secs(30)))
            .build();
        Pages::Online(config.into())
    } else if let Some(dir) = args.html_dir {
        Pages::Local(dir)
    } else {
        Pages::Offline
    };
    for set in SETS {
        check_set(set, &pages)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    #[test]
    fn all_reviewed_selections_match_offline() -> Result<()> {
        verify(WorkshopArgs {
            online: false,
            html_dir: None,
        })
    }

    #[test]
    fn online_and_saved_pages_are_mutually_exclusive() {
        let cli = <WorkshopArgs as clap::Args>::augment_args(clap::Command::new("verify"));
        let error = cli
            .try_get_matches_from(["verify", "--online", "pages"])
            .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[test]
    fn local_articles_match_by_number_and_paragraph_not_page_order() -> Result<()> {
        let set = &SETS[1];
        let source = &set.sources[0];
        let mut html = format!("<h1>{}</h1>{} {}", source.title, source.issue, source.date);
        // Reconstruct only the selected text in a temporary HTML fixture. Article
        // 17 contributes its second paragraph, while 18 contributes both.
        let csv = read_csv(set.csv, "编号,标题,摘要,年份,机构", 18)?;
        let mut articles = std::collections::BTreeMap::new();
        for (selection, row) in source.select.split_whitespace().zip(csv.lines().skip(1)) {
            let (article, part) = selection.split_once('.').unwrap_or((selection, ""));
            let parts = articles.entry(article).or_insert(["omitted", "omitted"]);
            parts[usize::from(part == "二")] = row.split(',').nth(2).unwrap();
            if part.is_empty() {
                parts[1] = "";
            }
        }
        for (article, [first, second]) in articles {
            write!(
                html,
                "<P class='law'><b>第{article}条</b>&nbsp;{first}</P><p>{second}</p>"
            )?;
            html.push_str("<p>第二章</p><p>ignored</p>");
        }
        let dir = tempfile::tempdir()?;
        let file = dir.path().join(source.file);
        let pages = Pages::Local(dir.path().to_owned());
        fs::write(&file, &html)?;
        check_set(set, &pages)?;

        for bad in [
            html.replace(source.issue, "other"),
            html.replace(source.date, "other"),
            html.replace(source.title, "other"),
            html.replace("第十八条", "第十七条"),
            html.replace("第十七条", "第十条"),
            html.replace("第十七条</b>&nbsp;omitted</P><p>", "第十七条</b>"),
            html.replace("第十八条</b>", "第十八条</b>mismatch"),
        ] {
            fs::write(&file, bad)?;
            assert!(check_set(set, &pages).is_err());
        }
        Ok(())
    }
}
