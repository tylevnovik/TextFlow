//! Dictionary rules use Python-style replacements. Compile templates once,
//! count and substitute in a single pass and propagate all VM errors.
use anyhow::{Context, Result, bail, ensure};
use fancy_regex::{Regex as Extended, RegexBuilder, RegexInput};
use regex::Regex;
use std::{iter::Peekable, str::Chars, sync::OnceLock};

const MAX_PATTERN: usize = 64 * 1024;
const MAX_EXTENDED: usize = 8192;
const MAX_MATCHES: usize = 1_000_000;
const MAX_EXTRA_BYTES: usize = 8 * 1024 * 1024;
const MAX_BACKTRACK: usize = 250_000;

enum Matcher {
    Fast(Regex),
    Extended(Box<Extended>),
}

pub(crate) struct RuleRegex {
    normal: Program,
    final_newline: Option<Box<Program>>,
    template: Template,
}

struct Program {
    matcher: Matcher,
    // Python tries a nonempty alternative at the same position after an
    // empty match. Only patterns that match empty need this second program.
    nonempty: OnceLock<fancy_regex::Result<Option<Box<Extended>>>>,
}

fn extended(pattern: &str, nonempty: bool) -> fancy_regex::Result<Extended> {
    RegexBuilder::new(pattern)
        .backtrack_limit(MAX_BACKTRACK)
        .delegate_size_limit(4 << 20)
        .delegate_dfa_size_limit(2 << 20)
        .max_prog_size(16_384)
        .ignore_numbered_groups_when_named_groups_exist(false)
        .find_not_empty(nonempty)
        .build()
}

// An octal escape starts with 0 or contains three octal digits. In a class,
// references to groups are not permitted, so 1–2 digits also denote octal.
fn octal(first: char, chars: &mut Peekable<Chars<'_>>, in_class: bool) -> Result<Option<u8>> {
    if !first.is_digit(8)
        || (first != '0'
            && !in_class
            && chars.clone().take_while(|c| c.is_digit(8)).take(2).count() < 2)
    {
        return Ok(None);
    }
    let mut value = first.to_digit(8).unwrap();
    for _ in 0..2 {
        if let Some(d) = chars.next_if(|c| c.is_digit(8)) {
            value = value * 8 + d.to_digit(8).unwrap();
        }
    }
    Ok(Some(value.try_into().context("八进制转义超出范围")?))
}

// Match Python 3.12's \Z (absolute end) and $ (also just before a final
// newline). Preserve class members and escaped '$', and reject non-Python
// subroutine calls before handing input to the extended matcher.
fn translate(source: &str, final_newline: bool) -> Result<String> {
    let mut pattern = String::with_capacity(source.len());
    let mut in_class = false;
    let source = if let Some(rest) = source.strip_prefix("(?a)") {
        pattern.push_str("(?-u)");
        rest
    } else {
        source
    };
    let mut chars = source.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                let next = chars.next().context("正则模式末尾缺少转义字符")?;
                ensure!(
                    !matches!(next, 'g' | 'K' | 'k' | 'G'),
                    "正则模式不支持 \\{next}，请检查是否使用了其他引擎的语法"
                );
                if let Some(value) = octal(next, &mut chars, in_class)? {
                    pattern.push_str(&format!("\\x{value:02x}"));
                    continue;
                }
                match (next, in_class) {
                    ('Z', false) => pattern.push_str(r"\z"),
                    ('B', false) => pattern.push_str(r"(?!\A\z)\B"),
                    ('b', true) => pattern.push_str(r"\x08"),
                    _ => {
                        pattern.push('\\');
                        pattern.push(next);
                    }
                }
            }
            '[' if !in_class => {
                in_class = true;
                pattern.push(ch);
                if chars.next_if_eq(&'^').is_some() {
                    pattern.push('^')
                }
                if chars.next_if_eq(&']').is_some() {
                    pattern.push(']')
                }
            }
            ']' => {
                in_class = false;
                pattern.push(ch);
            }
            '(' if !in_class && chars.peek() == Some(&'?') => {
                let mut flag = chars.clone().skip(1);
                ensure!(
                    !matches!(
                        (flag.next(), flag.next()),
                        (Some('R' | '&' | '0'..='9' | '+'), _)
                            | (Some('P'), Some('>'))
                            | (Some('-'), Some('0'..='9'))
                    ),
                    "正则模式不支持递归或子程序调用"
                );
                pattern.push(ch);
            }
            '$' if !in_class && final_newline => pattern.push_str(r"(?=$|\n\z)"),
            _ => pattern.push(ch),
        }
    }
    Ok(pattern)
}

fn compile(source: &str) -> Result<Program> {
    let matcher = match Regex::new(source) {
        Ok(re) => Matcher::Fast(re),
        Err(_) => {
            ensure!(
                source.len() <= MAX_EXTENDED,
                "需要扩展匹配的正则模式最多 8 KiB"
            );
            Matcher::Extended(Box::new(extended(source, false)?))
        }
    };
    Ok(Program {
        matcher,
        nonempty: OnceLock::new(),
    })
}

pub(crate) fn pattern(source: &str, target: &str) -> Result<RuleRegex> {
    ensure!(
        source.len() <= MAX_PATTERN && target.len() <= MAX_PATTERN,
        "正则模式和替换文本每项最多 64 KiB"
    );
    let build = |newline| {
        translate(source, newline)
            .and_then(|s| compile(&s))
            .with_context(|| {
                format!("无法编译正则「{source}」，请检查模式语法，或将复杂规则拆分后重试")
            })
    };
    let normal = build(false)?;
    let final_newline = source
        .contains('$')
        .then(|| build(true).map(Box::new))
        .transpose()?;
    let template = match &normal.matcher {
        Matcher::Fast(re) => Template::parse(target, re.capture_names()),
        Matcher::Extended(re) => Template::parse(target, re.capture_names()),
    }
    .with_context(|| format!("正则「{source}」的替换文本无效"))?;
    Ok(RuleRegex {
        normal,
        final_newline,
        template,
    })
}

// Dollars are ordinary characters in a Python replacement string.
enum Part {
    Text(String),
    Group(usize),
}

struct Template {
    parts: Vec<Part>,
    groups: bool,
}

impl Template {
    fn parse<'a>(target: &str, names: impl Iterator<Item = Option<&'a str>>) -> Result<Self> {
        let mut parts = Vec::new();
        let mut groups = false;
        let mut literal = String::from(" ");
        let mut s = target.chars().peekable();
        let names: Vec<_> = names.collect();
        while let Some(c) = s.next() {
            if c != '\\' {
                literal.push(c);
                continue;
            }
            let escaped = s.next().context("替换文本末尾的反斜杠需要写成 \\\\")?;
            let group = match escaped {
                'g' => {
                    ensure!(
                        s.next() == Some('<'),
                        "捕获组引用需写为 \\g<编号> 或 \\g<名称>"
                    );
                    let mut name = String::new();
                    loop {
                        match s.next().context("捕获组引用缺少 >")? {
                            '>' => break,
                            ch => name.push(ch),
                        }
                    }
                    ensure!(!name.is_empty(), "捕获组引用不能为空");
                    if name.bytes().all(|b| b.is_ascii_digit()) {
                        name.parse().context("捕获组编号过大")?
                    } else {
                        names
                            .iter()
                            .position(|entry| *entry == Some(name.as_str()))
                            .with_context(|| format!("捕获组「{name}」不存在"))?
                    }
                }
                '0'..='9' => {
                    if let Some(value) = octal(escaped, &mut s, false)? {
                        literal.push(char::from(value));
                        continue;
                    }
                    let group = escaped.to_digit(10).unwrap() as usize;
                    if let Some(d) = s.next_if(char::is_ascii_digit) {
                        group * 10 + d.to_digit(10).unwrap() as usize
                    } else {
                        group
                    }
                }
                _ => {
                    let escaped = match escaped {
                        '\\' => '\\',
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        'b' => '\u{8}',
                        'v' => '\u{b}',
                        'a' => '\u{7}',
                        'f' => '\u{c}',
                        c if c.is_ascii_alphabetic() => bail!("替换文本不支持转义 \\{c}"),
                        c => {
                            literal.push('\\');
                            c
                        }
                    };
                    literal.push(escaped);
                    continue;
                }
            };
            ensure!(
                group < names.len(),
                "替换文本引用的第 {group} 个捕获组不存在"
            );
            if !literal.is_empty() {
                parts.push(Part::Text(std::mem::take(&mut literal)));
            }
            parts.push(Part::Group(group));
            groups = true;
        }
        literal.push(' ');
        parts.push(Part::Text(literal));
        Ok(Self { parts, groups })
    }
}

struct Output<'a> {
    input: &'a str,
    template: &'a Template,
    max_len: usize,
    count: usize,
    last: usize,
    text: String,
}

impl<'a> Output<'a> {
    fn push(&mut self, s: &str) -> Result<()> {
        ensure!(
            s.len() <= self.max_len - self.text.len(),
            "正则替换后文本增量超过单篇 8 MiB 上限"
        );
        self.text.push_str(s);
        Ok(())
    }

    fn add(
        &mut self,
        start: usize,
        end: usize,
        mut capture: impl FnMut(usize) -> Option<&'a str>,
    ) -> Result<()> {
        ensure!(self.count < MAX_MATCHES, "单篇单条正则命中超过 100 万次");
        self.push(&self.input[self.last..start])?;
        for part in &self.template.parts {
            match part {
                Part::Text(s) => self.push(s)?,
                Part::Group(i) => self.push(capture(*i).unwrap_or(""))?,
            }
        }
        self.count += 1;
        self.last = end;
        Ok(())
    }

    fn extended(&mut self, captures: &fancy_regex::Captures<'a, str>) -> Result<bool> {
        let m = captures.get(0).context("缺少正则完整匹配")?;
        self.add(m.start(), m.end(), |i| captures.get(i).map(|g| g.as_str()))?;
        Ok(m.start() == m.end())
    }
}

impl Program {
    fn retry(&self, output: &mut Output<'_>) -> Result<bool> {
        let alternate = self.nonempty.get_or_init(|| {
            let pattern = match &self.matcher {
                Matcher::Fast(re) => re.as_str(),
                Matcher::Extended(re) => re.as_str(),
            };
            match extended(pattern, true) {
                Err(fancy_regex::Error::CompileError(e))
                    if matches!(*e, fancy_regex::CompileError::PatternCanNeverMatch) =>
                {
                    Ok(None)
                }
                other => other.map(|re| Some(Box::new(re))),
            }
        });
        if let Some(re) = alternate.as_ref().map_err(Clone::clone)?
            && let Some(captures) = re.captures_input(
                RegexInput::new(output.input)
                    .from_pos(output.last)
                    .anchored(true),
            )?
        {
            ensure!(!output.extended(&captures)?, "正则重试返回了空匹配");
            return Ok(true);
        }
        Ok(false)
    }
}

impl RuleRegex {
    pub(super) fn substitute(
        &self,
        input: &str,
        initial_len: usize,
    ) -> Result<Option<(String, usize)>> {
        let program = match &self.final_newline {
            Some(program) if input.ends_with('\n') => program.as_ref(),
            _ => &self.normal,
        };
        let mut output = Output {
            input,
            template: &self.template,
            max_len: initial_len.saturating_add(MAX_EXTRA_BYTES),
            count: 0,
            last: 0,
            text: String::new(),
        };
        let mut pos = 0;
        loop {
            let empty = match &program.matcher {
                Matcher::Fast(re) if !self.template.groups => {
                    let Some(m) = re.find_at(input, pos) else {
                        break;
                    };
                    output.add(m.start(), m.end(), |_| None)?;
                    m.is_empty()
                }
                Matcher::Fast(re) => {
                    let Some(captures) = re.captures_at(input, pos) else {
                        break;
                    };
                    let m = captures.get(0).context("缺少正则完整匹配")?;
                    output.add(m.start(), m.end(), |i| captures.get(i).map(|m| m.as_str()))?;
                    m.is_empty()
                }
                Matcher::Extended(re) => {
                    let Some(captures) = re.captures_from_pos(input, pos)? else {
                        break;
                    };
                    output.extended(&captures)?
                }
            };
            if empty && output.last == input.len() {
                break;
            }
            if empty && !program.retry(&mut output)? {
                let Some(c) = input[output.last..].chars().next() else {
                    break;
                };
                pos = output.last + c.len_utf8();
            } else {
                pos = output.last;
            }
        }
        if output.count == 0 {
            return Ok(None);
        }
        output.push(&input[output.last..])?;
        Ok(Some((output.text, output.count)))
    }
}
