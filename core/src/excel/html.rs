use anyhow::{Context, Result, ensure};
use scraper::{Html, Selector};
use serde::Serialize;

pub const MAX_HTML: usize = 8 * 1024 * 1024;
const START: &str = "<!--StartFragment-->";
const END: &str = "<!--EndFragment-->";

/// CF_HTML positions are byte offsets, including non-ASCII SourceURL headers.
pub fn extract(input: &str) -> Result<String> {
    ensure!(
        input.len() <= MAX_HTML && !input.is_empty(),
        "Excel HTML은 8 MiB 이하여야 합니다"
    );
    let input = input.trim_end_matches('\0');
    if !input.starts_with("Version:") {
        return Ok(input.to_owned());
    }
    let position = |key: &str| -> Option<usize> {
        input
            .lines()
            .take_while(|line| !line.starts_with('<'))
            .find_map(|line| line.strip_prefix(key))
            .and_then(|s| s.trim().parse().ok())
    };
    if let (Some(start), Some(end)) = (position("StartHTML:"), position("EndHTML:"))
        && let Some(html) = input
            .get(start..end)
            .filter(|s| s.trim_start().starts_with('<'))
    {
        return Ok(html.to_owned());
    }
    let start = input.find('<').context("클립보드 HTML이 없습니다")?;
    Ok(input[start..].to_owned())
}

#[derive(Serialize)]
pub struct Cell {
    pub text: String,
    pub colspan: usize,
    pub rowspan: usize,
}
#[derive(Serialize)]
pub struct Table {
    pub rows: Vec<Vec<Cell>>,
    pub total_rows: usize,
    pub text: String,
    pub markdown: String,
}

/// Parsing is for indexing and the text-only fallback preview. Never serialize the
/// parse tree over the original: Excel CSS, Office comments and VML must survive.
pub fn inspect(source: &str) -> Result<Table> {
    ensure!(source.len() <= MAX_HTML, "Excel HTML exceeds limit");
    let document = Html::parse_document(source);
    let tables = Selector::parse("table").unwrap();
    ensure!(
        document.select(&tables).next().is_some(),
        "클립보드에 Excel 표가 없습니다"
    );
    let row_selector = Selector::parse("tr").unwrap();
    let mut rows = Vec::new();
    let mut text = String::new();
    let mut markdown = String::new();
    let mut total_rows = 0;
    for row in document.select(&row_selector) {
        total_rows += 1;
        ensure!(total_rows <= 10_000, "표는 10,000행 이하여야 합니다");
        let mut cells = Vec::new();
        for cell in row
            .child_elements()
            .filter(|e| matches!(e.value().name(), "td" | "th"))
        {
            ensure!(cells.len() < 256, "표는 행당 256셀 이하여야 합니다");
            let value = cell
                .text()
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let span = |key| {
                cell.value()
                    .attr(key)
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 1000)
            };
            cells.push(Cell {
                text: value,
                colspan: span("colspan"),
                rowspan: span("rowspan"),
            });
        }
        if cells.is_empty() {
            continue;
        }
        text.push_str(
            &cells
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>()
                .join("\t"),
        );
        text.push('\n');
        markdown.push_str("| ");
        markdown.push_str(
            &cells
                .iter()
                .map(|c| c.text.replace('\\', "\\\\").replace('|', "\\|"))
                .collect::<Vec<_>>()
                .join(" | "),
        );
        markdown.push_str(" |\n");
        if total_rows == 1 {
            markdown.push_str(&format!("|{}|\n", vec![" --- "; cells.len()].join("|")));
        }
        ensure!(
            text.len() <= 1024 * 1024 && markdown.len() <= 2 * 1024 * 1024,
            "표 검색 텍스트 한도를 넘었습니다"
        );
        if rows.len() < 200 {
            rows.push(cells);
        }
    }
    ensure!(!rows.is_empty(), "표에 셀이 없습니다");
    Ok(Table {
        rows,
        total_rows,
        text,
        markdown,
    })
}

// Find a real tag's end without splitting quoted attribute values.
fn tag(source: &str, name: &str) -> Option<(usize, usize)> {
    let lower = source.to_ascii_lowercase();
    let bytes = source.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if lower[at..].starts_with("<!--") {
            at += lower[at + 4..].find("-->")? + 7;
            continue;
        }
        if bytes[at] == b'<'
            && lower[at + 1..].starts_with(name)
            && bytes
                .get(at + 1 + name.len())
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>')
        {
            let mut quote = 0;
            for (index, &byte) in bytes.iter().enumerate().skip(at + name.len() + 1) {
                if quote != 0 {
                    if byte == quote {
                        quote = 0;
                    }
                } else if byte == b'\'' || byte == b'"' {
                    quote = byte;
                } else if byte == b'>' {
                    return Some((at, index + 1));
                }
            }
            return None;
        }
        at += source[at..].chars().next()?.len_utf8();
    }
    None
}

fn markers(source: &str) -> String {
    let mut result = String::new();
    let mut rest = source;
    while let Some(start) = rest.find("<!--") {
        let Some(end) = rest[start + 4..].find("-->").map(|n| n + start + 4) else {
            break;
        };
        result.push_str(&rest[..start]);
        let comment = rest[start + 4..end].trim();
        if comment.eq_ignore_ascii_case("StartFragment") {
            result.push_str(START);
        } else if comment.eq_ignore_ascii_case("EndFragment") {
            result.push_str(END);
        } else {
            result.push_str(&rest[start..end + 3]);
        }
        rest = &rest[end + 3..];
    }
    result.push_str(rest);
    result
}

fn defaults(open: &str, values: &[(&str, &str)], overwrite: bool) -> String {
    let mut result = open.to_owned();
    for (name, value) in values {
        // Tokenize just the opening tag, retaining original attribute spelling.
        let bytes = result.as_bytes();
        let mut index = bytes
            .iter()
            .position(u8::is_ascii_whitespace)
            .unwrap_or(bytes.len() - 1);
        let mut found = None;
        while index < bytes.len() - 1 {
            while bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            if bytes[index] == b'>' {
                break;
            }
            let start = index;
            while index < bytes.len() - 1
                && !bytes[index].is_ascii_whitespace()
                && bytes[index] != b'='
            {
                index += 1;
            }
            let attr = &result[start..index];
            while bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            if bytes[index] == b'=' {
                index += 1;
                while bytes[index].is_ascii_whitespace() {
                    index += 1;
                }
                let quote = bytes[index];
                if matches!(quote, b'\'' | b'"') {
                    index += 1;
                    while index < bytes.len() - 1 && bytes[index] != quote {
                        index += 1;
                    }
                    if bytes[index] == quote {
                        index += 1;
                    }
                } else {
                    while index < bytes.len() - 1 && !bytes[index].is_ascii_whitespace() {
                        index += 1;
                    }
                }
            }
            if attr.eq_ignore_ascii_case(name) {
                found = Some((start, index));
                break;
            }
        }
        if let Some((start, end)) = found {
            if overwrite {
                result.replace_range(start..end, &format!("{name}=\"{value}\""));
            }
        } else {
            result.insert_str(result.len() - 1, &format!(" {name}=\"{value}\""));
        }
    }
    result
}

pub fn clipboard_document(source: &str) -> String {
    let mut source = markers(source);
    if tag(&source, "html").is_none() {
        // Leading style/meta tags belong to the head even when Excel supplies a fragment.
        let mut head_end = 0;
        loop {
            let rest = &source[head_end..];
            let skip = rest.len() - rest.trim_start().len();
            let lower = rest[skip..].to_ascii_lowercase();
            let length = if lower.starts_with("<style") {
                tag(&rest[skip..], "/style").map(|(_, end)| end)
            } else if lower.starts_with("<meta") {
                tag(&rest[skip..], "meta").map(|(_, end)| end)
            } else if lower.starts_with("<link") {
                tag(&rest[skip..], "link").map(|(_, end)| end)
            } else {
                None
            };
            match length {
                Some(length) => head_end += skip + length,
                None => break,
            }
        }
        source = format!(
            "<html><head>{}</head><body>{}</body></html>",
            &source[..head_end],
            &source[head_end..]
        );
    }
    if let Some((start, end)) = tag(&source, "html") {
        let opening = defaults(
            &source[start..end],
            &[
                ("xmlns", "http://www.w3.org/TR/REC-html40"),
                ("xmlns:o", "urn:schemas-microsoft-com:office:office"),
                ("xmlns:x", "urn:schemas-microsoft-com:office:excel"),
                ("xmlns:v", "urn:schemas-microsoft-com:vml"),
            ],
            true,
        );
        source.replace_range(start..end, &opening);
    }
    if tag(&source, "head").is_none()
        && let Some((_, end)) = tag(&source, "html")
    {
        source.insert_str(end, "<head></head>");
    }
    let document = Html::parse_document(&source);
    let has = |selector: &str, attr: &str, value: &str| {
        document
            .select(&Selector::parse(selector).unwrap())
            .any(|node| {
                node.value()
                    .attr(attr)
                    .is_some_and(|s| s.eq_ignore_ascii_case(value))
            })
    };
    let mut additions = String::new();
    if !document
        .select(&Selector::parse("meta[charset]").unwrap())
        .any(|_| true)
        && !has("meta", "http-equiv", "content-type")
    {
        additions.push_str("<meta charset=\"utf-8\">");
    }
    for (selector, attr, value, markup) in [
        (
            "meta",
            "name",
            "progid",
            "<meta name=\"ProgId\" content=\"Excel.Sheet\">",
        ),
        (
            "meta",
            "name",
            "generator",
            "<meta name=\"Generator\" content=\"Microsoft Excel\">",
        ),
        (
            "link",
            "rel",
            "main-file",
            "<link rel=\"Main-File\" href=\"../ti6zcm.htm\">",
        ),
        (
            "link",
            "rel",
            "file-list",
            "<link rel=\"File-List\" href=\"filelist.xml\">",
        ),
    ] {
        if !has(selector, attr, value) {
            additions.push_str(markup);
        }
    }
    if !document
        .select(&Selector::parse("style").unwrap())
        .any(|node| {
            let text = node.text().collect::<String>();
            text.contains("mso-") && text.contains("<!--")
        })
    {
        additions.push_str("<style><!--\ntable {mso-displayed-decimal-separator:\"\\.\";mso-displayed-thousand-separator:\"\\,\";}\n--></style>");
    }
    if let Some((_, end)) = tag(&source, "head") {
        source.insert_str(end, &additions);
    }
    if tag(&source, "body").is_none() {
        let start = tag(&source, "/head").map_or(0, |(_, end)| end);
        let end = tag(&source, "/html").map_or(source.len(), |(start, _)| start);
        if start <= end {
            source.insert_str(end, "</body>");
            source.insert_str(start, "<body>");
        }
    }
    if let Some((start, end)) = tag(&source, "body") {
        source.replace_range(
            start..end,
            &defaults(
                &source[start..end],
                &[("link", "#0563C1"), ("vlink", "#954F72")],
                false,
            ),
        );
    }
    if let (Some((_, open)), Some((close, _))) = (tag(&source, "body"), tag(&source, "/body"))
        && open <= close
    {
        let strip = |s: &str| s.replace(START, "").replace(END, "");
        let body = &source[open..close];
        let valid = body.matches(START).count() == 1
            && body.matches(END).count() == 1
            && body.find(START) < body.find(END);
        let body = if valid {
            body.to_owned()
        } else {
            format!("{START}{}{END}", strip(body))
        };
        return format!(
            "{}{}{}",
            strip(&source[..open]),
            body,
            strip(&source[close..])
        );
    }
    format!("{START}{}{END}", source.replace(START, "").replace(END, ""))
}

pub fn cf_html(source: &str) -> Result<Vec<u8>> {
    let document = clipboard_document(source);
    let header = |a, b, c, d| {
        format!(
            "Version:0.9\r\nStartHTML:{a:010}\r\nEndHTML:{b:010}\r\nStartFragment:{c:010}\r\nEndFragment:{d:010}\r\n"
        )
    };
    let start = header(0, 0, 0, 0).len();
    let fragment = document.find(START).context("Missing fragment")? + START.len();
    let end_fragment = fragment
        + document[fragment..]
            .find(END)
            .context("Missing fragment end")?;
    let mut result = header(
        start,
        start + document.len(),
        start + fragment,
        start + end_fragment,
    )
    .into_bytes();
    ensure!(result.len() == start, "CF_HTML offset limit");
    result.extend_from_slice(document.as_bytes());
    result.push(0);
    Ok(result)
}
