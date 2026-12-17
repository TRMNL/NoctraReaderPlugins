//! Helpers shared by template plugins (Madara, MangaThemesia): the parts every
//! WordPress manga theme needs, like lazy-loaded images, multilingual status
//! labels and dates.

use noctra_plugin_sdk::prelude::*;
use noctra_plugin_sdk::text::collapse_whitespace;
use std::collections::BTreeMap;

/// The site a template plugin was installed for, with its options.
#[derive(Debug, Clone, Default)]
pub struct Site {
    /// Address without a trailing slash, such as `https://example.com`.
    pub base: String,
    pub options: BTreeMap<String, String>,
}

impl Site {
    /// The host's site, or `example` (for validation and tests) when there is none.
    pub fn current(example: &str) -> Self {
        match noctra_plugin_sdk::site() {
            Some(s) => Self::new(&s.base_url, s.options),
            None => Self::new(example, BTreeMap::new()),
        }
    }

    pub fn new(base: &str, options: BTreeMap<String, String>) -> Self {
        Self { base: base.trim().trim_end_matches('/').to_owned(), options }
    }

    /// An option, when set and not blank.
    pub fn option(&self, key: &str) -> Option<&str> {
        self.options.get(key).map(|v| v.trim()).filter(|v| !v.is_empty())
    }

    pub fn flag(&self, key: &str, default: bool) -> bool {
        match self.option(key) {
            Some("true") => true,
            Some("false") => false,
            _ => default,
        }
    }

    /// A site's own selector, if it set one that this parser understands; `default` otherwise.
    /// Mihon extensions are written for Jsoup, whose `:contains()` and similar aren't CSS.
    pub fn selector(&self, key: &str, default: &str) -> String {
        match self.option(key) {
            Some(css) if noctra_plugin_sdk::html::selector(css).is_ok() => css.to_owned(),
            _ => default.to_owned(),
        }
    }

    pub fn url(&self, path: &str) -> String {
        absolute_url(&self.base, path)
    }

    /// `href` relative to the site when it is on the site, so keys survive a change
    /// of domain; anything else stays absolute.
    pub fn key(&self, href: &str) -> String {
        let href = href.trim();
        let bare = |u: &str| u.split_once("://").map_or(u, |(_, r)| r).trim_start_matches("www.").to_owned();
        let host = bare(&self.base);
        let full = bare(href);
        match full.strip_prefix(&host) {
            Some(rest) if href.contains("://") && (rest.is_empty() || rest.starts_with('/')) => {
                if rest.is_empty() {
                    "/".to_owned()
                } else {
                    rest.to_owned()
                }
            }
            _ => href.to_owned(),
        }
    }
}

/// Filter options from `(id, name)` pairs.
pub fn options(pairs: &[(&str, &str)]) -> Vec<FilterOption> {
    pairs.iter().map(|(id, name)| FilterOption::new(*id, *name)).collect()
}

/// A pick-one filter.
pub fn select_filter(id: &str, name: &str, pairs: &[(&str, &str)], default: Option<&str>) -> Filter {
    Filter::Select { id: id.into(), name: name.into(), options: options(pairs), default: default.map(str::to_owned) }
}

/// A pick-any filter.
pub fn multi_filter(id: &str, name: &str, options: Vec<FilterOption>, can_exclude: bool) -> Filter {
    Filter::Multi { id: id.into(), name: name.into(), options, can_exclude }
}

/// `(id, name)` pairs from links or inputs on a page, first of each id kept, blanks
/// skipped. `id` reads the value from an element; the name is its text.
pub fn collect_options(
    root: ElementRef<'_>,
    css: &str,
    id: impl Fn(ElementRef<'_>) -> Option<String>,
) -> Vec<FilterOption> {
    let mut out: Vec<FilterOption> = Vec::new();
    for el in root.select_all(css).unwrap_or_default() {
        let (Some(id), Some(name)) = (id(el).filter(|v| !v.trim().is_empty()), clean_text(el)) else { continue };
        if !out.iter().any(|o| o.id == id) {
            out.push(FilterOption::new(id.trim(), name));
        }
    }
    out
}

/// The last non-empty path segment of a URL, such as `action` for `/manga-genre/action/`.
pub fn last_segment(href: &str) -> Option<String> {
    let path = href.split(['?', '#']).next().unwrap_or(href);
    path.trim_end_matches('/').rsplit('/').next().filter(|s| !s.is_empty() && !s.contains(':')).map(str::to_owned)
}

/// Builds an `application/x-www-form-urlencoded` body.
pub fn form(fields: &[(&str, &str)]) -> String {
    fields.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect::<Vec<_>>().join("&")
}

/// Percent-encodes for a query string or form body (spaces as `+`).
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The image address of an `<img>`: the lazy-loading attributes WordPress themes
/// use first, then the largest `srcset` candidate, then `src`.
pub fn image_url(site: &Site, img: ElementRef<'_>) -> Option<String> {
    for attr in ["data-src", "data-lazy-src", "data-lzl-src", "data-cfsrc", "data-manga-src", "data-original"] {
        if let Some(v) = img.attr(attr).map(str::trim).filter(|v| !v.is_empty() && !v.starts_with("data:")) {
            return Some(site.url(v));
        }
    }
    if let Some(best) = img.attr("srcset").and_then(largest_srcset) {
        return Some(site.url(&best));
    }
    img.attr("src").map(str::trim).filter(|v| !v.is_empty() && !v.starts_with("data:")).map(|v| site.url(v))
}

/// The widest candidate of a `srcset` ("a.jpg 300w, b.jpg 600w" → "b.jpg").
pub fn largest_srcset(srcset: &str) -> Option<String> {
    srcset
        .split(',')
        .filter_map(|c| {
            let mut parts = c.split_whitespace();
            let url = parts.next()?;
            let size = parts.next().and_then(|d| d.trim_end_matches(['w', 'x']).parse::<f32>().ok()).unwrap_or(0.0);
            Some((url.to_owned(), size))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(u, _)| u)
}

/// Text of an element, `None` when empty or a placeholder like "-" or "N/A".
pub fn clean_text(el: ElementRef<'_>) -> Option<String> {
    let t = el.text_trimmed();
    let lower = t.to_lowercase();
    (!t.is_empty() && !["-", "n/a", "unknown", "updating"].contains(&lower.as_str())).then_some(t)
}

/// Every non-empty text of `css` within `root`, split on commas, without repeats.
pub fn texts(root: ElementRef<'_>, css: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for el in root.select_all(css).unwrap_or_default() {
        let Some(t) = clean_text(el) else { continue };
        for part in t.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            if !out.iter().any(|o| o.eq_ignore_ascii_case(part)) {
                out.push(part.to_owned());
            }
        }
    }
    out
}

/// Reads a status label in any of the languages these themes are used in.
pub fn parse_status(label: &str) -> PublishStatus {
    const ONGOING: &[&str] = &[
        "ongoing",
        "on going",
        "updating",
        "publishing",
        "releasing",
        "new season",
        "mass released",
        "en curso",
        "en cours",
        "em lançamento",
        "em andamento",
        "ativo",
        "lançando",
        "in corso",
        "in arrivo",
        "devam ediyor",
        "devam eden",
        "güncel",
        "berjalan",
        "продолжается",
        "онгоінг",
        "виходить",
        "đang tiến hành",
        "đang ra",
        "còn nữa",
        "مستمرة",
        "مستمر",
        "連載中",
        "连载中",
        "emision",
        "emisión",
        "publicando",
        "en marcha",
    ];
    const COMPLETED: &[&str] = &[
        "completed",
        "complete",
        "finished",
        "completo",
        "completado",
        "concluído",
        "concluido",
        "finalizado",
        "complété",
        "terminé",
        "achevé",
        "fini",
        "completata",
        "tamamlandı",
        "bitti",
        "tamat",
        "завершено",
        "hoàn thành",
        "مكتملة",
        "مكتمل",
        "完結",
        "已完结",
        "one-shot",
    ];
    const HIATUS: &[&str] = &[
        "hiatus",
        "on hold",
        "pausado",
        "en pause",
        "en attente",
        "en espera",
        "beklemede",
        "заморожено",
        "متوقف",
        "tạm dừng",
    ];
    const CANCELLED: &[&str] = &[
        "cancelled",
        "canceled",
        "dropped",
        "discontinued",
        "cancelado",
        "cancellato",
        "abandonné",
        "annulé",
        "ملغي",
        "заброшено",
    ];
    let s = label.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| s.contains(w));
    if any(COMPLETED) {
        PublishStatus::Completed
    } else if any(CANCELLED) {
        PublishStatus::Cancelled
    } else if any(HIATUS) {
        PublishStatus::Hiatus
    } else if any(ONGOING) {
        PublishStatus::Ongoing
    } else {
        PublishStatus::Unknown
    }
}

/// The value next to a label such as "Status" or "Author", in the label/value
/// layouts these themes use (`<div>Status <i>Ongoing</i></div>`, a table row, or
/// `<span><b>Status:</b> Ongoing</span>`). `labels` are lowercase, in several languages.
pub fn labelled(root: ElementRef<'_>, rows: &str, labels: &[&str]) -> Option<String> {
    let is_label = |t: &str| {
        let t = t.trim().trim_end_matches(':').trim().to_lowercase();
        labels.iter().any(|l| t == *l)
    };
    for row in root.select_all(rows).unwrap_or_default() {
        let text = row.text_trimmed();
        let lower = text.to_lowercase();
        if !labels.iter().any(|l| lower.contains(l)) {
            continue;
        }
        let value = row
            .select_all("i, a, span, td:last-child, div.summary-content, dd")
            .unwrap_or_default()
            .into_iter()
            .rev()
            .filter_map(clean_text)
            .find(|t| !is_label(t));
        if let Some(v) = value {
            return Some(v);
        }
        if let Some((_, after)) = text.split_once(':') {
            let after = after.trim();
            if !after.is_empty() {
                return Some(after.to_owned());
            }
        }
    }
    None
}

/// The element's own text, without its children's (a title without its "HOT" badge).
/// Falls back to all of its text when it has none of its own.
pub fn own_text(el: ElementRef<'_>) -> String {
    let own: String = el.children().filter_map(|n| n.value().as_text().map(|t| t.to_string())).collect();
    let own = collapse_whitespace(&own);
    if own.is_empty() { el.text_trimmed() } else { own }
}

/// Decodes standard base64 (padding optional, whitespace ignored).
pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in input.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The first JSON array of strings after any of `keys` (`"images": [...]`) in `text`.
pub fn json_string_array_after(text: &str, keys: &[&str]) -> Option<Vec<String>> {
    for key in keys {
        let mut from = 0;
        while let Some(i) = text[from..].find(key) {
            let after = &text[from + i + key.len()..];
            from += i + key.len();
            let rest = after.trim_start_matches(['"', '\'', ' ', '\t', '\n', '\r']);
            let Some(rest) = rest.strip_prefix([':', '=']) else { continue };
            let rest = rest.trim_start();
            if !rest.starts_with('[') {
                continue;
            }
            let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<Vec<String>>();
            if let Some(Ok(list)) = stream.next() {
                return Some(list);
            }
        }
    }
    None
}

// ---- dates ---------------------------------------------------------------------

/// Relative dates ("3 days ago") and the common absolute ones:
/// "2026-12-05", "December 5, 2026", "Dec 5, 2026", "5 December 2026", "12/05/2026".
pub fn parse_date(label: &str, now: i64) -> Option<i64> {
    if let Some(t) = parse_relative_date(label, now) {
        return Some(t);
    }
    let label = collapse_whitespace(label);
    let cleaned: String = label.chars().map(|c| if c == ',' || c == '.' { ' ' } else { c }).collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let num = |s: &str| s.trim_end_matches(|c: char| c.is_ascii_alphabetic()).parse::<i64>().ok();
    let (y, m, d) = match words.as_slice() {
        [one] if one.contains('-') => {
            let p: Vec<_> = one.split('-').collect();
            (
                p.first().and_then(|s| num(s))?,
                p.get(1).and_then(|s| num(s))?,
                p.get(2).and_then(|s| num(&s[..2.min(s.len())]))?,
            )
        }
        [one] if one.contains('/') => {
            let p: Vec<_> = one.split('/').collect();
            let (a, b) = (p.first().and_then(|s| num(s))?, p.get(1).and_then(|s| num(s))?);
            // 12/05/2026 is read as month first, unless the first number can't be a month.
            let (m, d) = if a > 12 { (b, a) } else { (a, b) };
            (p.get(2).and_then(|s| num(s))?, m, d)
        }
        [month, day, year, ..] if month_number(month).is_some() => (num(year)?, month_number(month)?, num(day)?),
        [day, month, year, ..] if month_number(month).is_some() => (num(year)?, month_number(month)?, num(day)?),
        _ => return None,
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(1970..=2200).contains(&y) {
        return None;
    }
    Some(days_from_civil(y, m, d) * 86_400)
}

fn month_number(word: &str) -> Option<i64> {
    let w = word.to_ascii_lowercase();
    let months = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    months.iter().position(|m| w.starts_with(m)).map(|i| i as i64 + 1)
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> Site {
        Site::new("https://example.com/", BTreeMap::new())
    }

    #[test]
    fn keys_are_site_relative() {
        let s = site();
        assert_eq!(s.base, "https://example.com");
        assert_eq!(s.key("https://example.com/manga/solo/"), "/manga/solo/");
        assert_eq!(s.key("https://www.example.com/manga/solo/"), "/manga/solo/");
        assert_eq!(s.key("https://cdn.other.com/x"), "https://cdn.other.com/x");
        assert_eq!(s.key("/manga/x/"), "/manga/x/");
    }

    #[test]
    fn selectors_fall_back_when_not_css() {
        let mut options = BTreeMap::new();
        options.insert("a".into(), "div.summary-heading:contains(Status) + div".into());
        options.insert("b".into(), "div.status".into());
        let s = Site::new("https://example.com", options);
        assert_eq!(s.selector("a", "div.x"), "div.x");
        assert_eq!(s.selector("b", "div.x"), "div.status");
        assert_eq!(s.selector("missing", "div.x"), "div.x");
    }

    #[test]
    fn images() {
        let html = Html::parse_fragment(
            r#"<img id="a" data-src=" /p/1.jpg " src="data:x"><img id="b" srcset="/s.jpg 300w, /l.jpg 1200w, /m.jpg 600w"><img id="c" src="https://cdn/c.jpg">"#,
        );
        let s = site();
        let get = |id: &str| image_url(&s, html.select_first(&format!("#{id}")).unwrap().unwrap());
        assert_eq!(get("a").as_deref(), Some("https://example.com/p/1.jpg"));
        assert_eq!(get("b").as_deref(), Some("https://example.com/l.jpg"));
        assert_eq!(get("c").as_deref(), Some("https://cdn/c.jpg"));
    }

    #[test]
    fn statuses_in_several_languages() {
        assert_eq!(parse_status("OnGoing"), PublishStatus::Ongoing);
        assert_eq!(parse_status("Completado"), PublishStatus::Completed);
        assert_eq!(parse_status("Status: Completed"), PublishStatus::Completed);
        assert_eq!(parse_status("مستمرة"), PublishStatus::Ongoing);
        assert_eq!(parse_status("On Hold"), PublishStatus::Hiatus);
        assert_eq!(parse_status("Dropped"), PublishStatus::Cancelled);
        assert_eq!(parse_status("Manhwa"), PublishStatus::Unknown);
    }

    #[test]
    fn labelled_values() {
        let html = Html::parse_document(
            r#"<div class="tsinfo"><div class="imptdt">Status <i>Ongoing</i></div><div class="imptdt">Type <a>Manhwa</a></div></div>
               <div class="fmed"><b>Author</b><span>Chugong</span></div>
               <div class="spe"><span><b>Artist:</b> DUBU</span></div>"#,
        );
        let root = html.root_element();
        let rows = ".tsinfo .imptdt, .fmed, .spe span";
        assert_eq!(labelled(root, rows, &["status"]).as_deref(), Some("Ongoing"));
        assert_eq!(labelled(root, rows, &["author"]).as_deref(), Some("Chugong"));
        assert_eq!(labelled(root, rows, &["artist"]).as_deref(), Some("DUBU"));
        assert_eq!(labelled(root, rows, &["year"]), None);
    }

    #[test]
    fn own_text_skips_badges() {
        let html = Html::parse_fragment(
            r#"<h1><span class="hot">HOT</span> Solo Leveling </h1><h2><span>Only child</span></h2>"#,
        );
        assert_eq!(own_text(html.select_first("h1").unwrap().unwrap()), "Solo Leveling");
        assert_eq!(own_text(html.select_first("h2").unwrap().unwrap()), "Only child");
    }

    #[test]
    fn base64_and_script_arrays() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVsbG8").unwrap(), b"hello");
        let script = r#"ts_reader.run({"prevUrl":"x","sources":[{"source":"Server 1","images":["https:\/\/cdn\/1.jpg","https:\/\/cdn\/2.jpg"]}]});"#;
        assert_eq!(json_string_array_after(script, &["images"]).unwrap(), ["https://cdn/1.jpg", "https://cdn/2.jpg"]);
        assert_eq!(json_string_array_after("var images = ['a']; images = [\"b\"]", &["images"]).unwrap(), ["b"]);
        assert!(json_string_array_after("no list", &["images"]).is_none());
    }

    #[test]
    fn forms_and_dates() {
        assert_eq!(form(&[("vars[s]", "solo leveling"), ("page", "0")]), "vars%5Bs%5D=solo+leveling&page=0");
        let day = |y, m, d| Some(days_from_civil(y, m, d) * 86_400);
        assert_eq!(parse_date("December 5, 2026", 0), day(2026, 12, 5));
        assert_eq!(parse_date(" 5 December   2026 ", 0), day(2026, 12, 5));
        assert_eq!(parse_date("25/12/2026", 0), day(2026, 12, 25));
        assert_eq!(parse_date("2 days ago", 1_000_000), Some(1_000_000 - 2 * 86_400));
        assert_eq!(parse_date("someday", 0), None);
    }
}
