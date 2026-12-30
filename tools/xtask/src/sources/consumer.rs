use super::{clean_text, read_csv};
use crate::common::digest;
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{fs, path::PathBuf};

const SHA256: &str = "24e55926fd52dec4cdd5ae6010af85dab23e2c604b959cdb0860d5e837014c0e";
const HEADER: &str = "id,title,text";
const COUNT: usize = 63;

#[derive(clap::Args)]
pub struct ConsumerArgs {
    /// 另与本地保存的商务部原始 HTML 逐字节比对提取结果
    html: Option<PathBuf>,
}

fn title(n: usize) -> String {
    const DIGITS: [&str; 10] = ["", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    let tens = match n / 10 {
        0 => String::new(),
        1 => "十".to_owned(),
        tens => format!("{}十", DIGITS[tens]),
    };
    format!("第{tens}{}条", DIGITS[n % 10])
}

fn extract(html: &str) -> Result<String> {
    ensure!(
        html.contains("2013年10月25日") && html.contains("第二次修正"),
        "请检查修正日期"
    );
    let paragraphs = Regex::new(r"(?s)<p>(.*?)</p>")?;
    let chapter = Regex::new(r"^第[一二三四五六七八]章")?;
    let heading = Regex::new(r"^(第[一二三四五六七八九十]+条)\s+(.+)$")?;
    let mut articles = Vec::new();
    for paragraph in paragraphs.captures_iter(html) {
        let text = paragraph[1].replace("&nbsp;", " ");
        let text = text.trim();
        if text.is_empty() || text == "<br />" || chapter.is_match(text) {
            continue;
        }
        let found = heading.captures(text);
        if found.is_none() && articles.is_empty() {
            continue;
        }
        ensure!(clean_text(text), "来源格式有变化，请核对正文");
        if let Some(parts) = found {
            let n = articles.len() + 1;
            ensure!(parts[1] == title(n), "条号须连续，应为{}", title(n));
            articles.push(format!("A{n:02},{},{}", &parts[1], &parts[2]));
            if n == COUNT {
                break;
            }
        } else if let Some(article) = articles.last_mut() {
            article.push('　');
            article.push_str(text);
        }
    }
    ensure!(articles.len() == COUNT, "来源应有 {COUNT} 条法条");
    Ok(format!("{HEADER}\n{}\n", articles.join("\n")))
}

pub fn verify(args: ConsumerArgs) -> Result<()> {
    let csv = read_csv("consumer.csv", HEADER, COUNT)?;
    let mut hits = Vec::new();
    for (n, line) in csv.lines().enumerate().skip(1) {
        let id = format!("A{n:02}");
        let cells: Vec<_> = line.split(',').collect();
        ensure!(
            cells.len() == 3 && cells[0] == id && cells[1] == title(n) && cells[2].ends_with('。'),
            "{id} 格式或条号有误"
        );
        let count = cells[2].matches("退货").count();
        if count > 0 {
            hits.push((n, count));
        }
    }
    ensure!(
        hits == [(24, 4), (25, 4), (48, 1), (52, 1), (54, 2), (56, 1)],
        "「退货」命中分布有变化，实际为 {hits:?}"
    );
    ensure!(digest(&csv) == SHA256, "consumer.csv 的 SHA-256 不符");
    if let Some(path) = args.html {
        let html = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
        ensure!(csv == extract(&html)?, "来源与随包 CSV 不同，请逐条复核");
        println!("商务部原页提取结果与随包 CSV 逐字节一致");
    }
    println!("63 条法条，6 条包含「退货」，字面共 13 次。SHA-256 {SHA256}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    #[test]
    fn reviewed_articles_round_trip_with_chapter_and_paragraph_breaks() -> Result<()> {
        verify(ConsumerArgs { html: None })?;
        let csv = read_csv("consumer.csv", HEADER, COUNT)?;
        let mut html = String::from("<p>2013年10月25日第二次修正</p><p>目录</p>");
        for row in csv.lines().skip(1) {
            let fields = row.split(',').collect::<Vec<_>>();
            let text = fields[2].replace('　', "</p><p>");
            write!(
                html,
                "<p>第一章</p><p><br /></p><p>{}&nbsp;{text}</p>",
                fields[1]
            )?;
        }
        html.push_str("<p>页脚</p>");
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("consumer.html");
        fs::write(&path, &html)?;
        verify(ConsumerArgs {
            html: Some(path.clone()),
        })?;
        fs::write(&path, html.replacen("为保护", "保护", 1))?;
        assert!(verify(ConsumerArgs { html: Some(path) }).is_err());
        assert!(extract(&html.replace("第二次修正", "第一次修正")).is_err());
        assert!(extract(&html.replacen("第二条", "第三条", 1)).is_err());
        for bad in ["<b>", ",", "&amp;", "\"", "\n"] {
            assert!(extract(&html.replacen("为保护", &format!("为{bad}保护"), 1)).is_err());
        }
        Ok(())
    }
}
