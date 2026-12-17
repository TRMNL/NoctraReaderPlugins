//! MangaBox: one reader for the MangaBox family (Mangakakalot, Manganato, Mangabat and
//! their mirrors), which share one site design and one chapter API.
//!
//! This is a template plugin. The app installs a copy per site, and the site's address
//! and settings come from the host through [`noctra_plugin_sdk::site`]:
//!
//! | Option | Meaning |
//! |---|---|
//! | `legacy` | `true` for mirrors still on the older design (search at `/search/story/…`, genre pages at `/genre/…`). |
//!
//! Lists and series pages are read in either design, whatever `legacy` says. Chapters
//! come from `/api/manga/<slug>/chapters`, and page images from the chapter page's
//! `cdns` and `chapterImages` script arrays (or its `<img>` tags, on older chapters).
//!
//! Series keys are `/manga/<slug>`; chapter keys are `/manga/<slug>/<chapter>`.

mod genres;

use noctra_plugin_sdk::prelude::*;
use noctra_plugin_sdk::text::collapse_whitespace;
use noctra_template_kit::{Site, clean_text, encode, last_segment, own_text, parse_status, select_filter};
use serde::Deserialize;
use serde_json::Value;

const EXAMPLE: &str = "https://www.mangagoku.com";

pub struct MangaBox {
    site: Site,
}

impl Source for MangaBox {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "mangabox".into(),
            name: "MangaBox".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            base_url: Site::current(EXAMPLE).base,
            lang: "en".into(),
            nsfw: false,
            supports_latest: true,
        }
    }

    fn new() -> Self {
        Self { site: Site::current(EXAMPLE) }
    }

    fn popular(&self, page: u32) -> Result<MangaPage> {
        self.list(&format!("{}/manga-list/hot-manga?page={page}", self.site.base))
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        self.list(&format!("{}/manga-list/latest-manga?page={page}", self.site.base))
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        self.filtered_search(query, page, &Filters::default())
    }

    fn filters(&self) -> Result<Vec<Filter>> {
        Ok(filter_list(self.legacy()))
    }

    fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
        match search_url(&self.site.base, self.legacy(), query, page, filters) {
            Some(url) => self.list(&url),
            None => self.latest(page),
        }
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        parse_details(&self.site, &self.get(&self.site.url(key))?, key)
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        let slug = slug_of(key);
        let now = noctra_plugin_sdk::now();
        let url = format!("{}/api/manga/{}/chapters?limit=-1", self.site.base, slug);
        let api = http::get(url)
            .header("Referer", self.site.url(key))
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Accept", "application/json")
            .send()
            .and_then(|r| r.json::<ApiResponse>());
        if let Ok(reply) = api {
            let chapters = api_chapters(&self.site, &slug, reply, now);
            if !chapters.is_empty() {
                return Ok(chapters);
            }
        }
        // Older mirrors list chapters on the series page.
        Ok(parse_chapter_list(&self.site, &self.get(&self.site.url(key))?, now))
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        let urls = parse_pages(&self.site, &self.get(&self.site.url(chapter_key))?);
        if urls.is_empty() {
            return Err(PluginError::parse("no page images found"));
        }
        let referer = vec![("Referer".to_owned(), format!("{}/", self.site.base))];
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(i, url)| PageEntry { index: i as u32, url, headers: referer.clone() })
            .collect())
    }
}

export_source!(MangaBox);

impl MangaBox {
    fn legacy(&self) -> bool {
        self.site.flag("legacy", false)
    }

    fn get(&self, url: &str) -> Result<String> {
        let body = http::get(url).header("Referer", format!("{}/", self.site.base)).send()?.text().to_owned();
        if body.trim_start().starts_with("REDIRECT :") {
            return Err(PluginError::parse("the site has moved to a new address"));
        }
        Ok(body)
    }

    fn list(&self, url: &str) -> Result<MangaPage> {
        parse_list(&self.site, &self.get(url)?)
    }
}

// ---- search ----------------------------------------------------------------------

pub fn filter_list(legacy: bool) -> Vec<Filter> {
    let sort: &[(&str, &str)] = if legacy {
        &[("latest", "Latest"), ("newest", "Newest"), ("topview", "Top read")]
    } else {
        &[
            ("latest", "Latest"),
            ("newest", "Newest"),
            ("views", "Top read"),
            ("az", "A → Z"),
            ("chapters", "Chapters"),
            ("follows", "Most followed"),
            ("rating", "Top rated"),
        ]
    };
    let mut genres = vec![FilterOption::new("all", "All")];
    genres.extend(genres::GENRES.iter().map(|(id, name)| FilterOption::new(*id, *name)));
    vec![
        select_filter("sort", "Order by", sort, Some("latest")),
        select_filter(
            "status",
            "Status",
            &[("all", "All"), ("completed", "Completed"), ("ongoing", "Ongoing")],
            Some("all"),
        ),
        Filter::Select { id: "genre".into(), name: "Genre".into(), options: genres, default: Some("all".into()) },
    ]
}

/// The search or browse address, or `None` when the filters ask for the latest list.
/// Filters are ignored when there is a query, as on the site.
pub fn search_url(base: &str, legacy: bool, query: &str, page: u32, filters: &Filters) -> Option<String> {
    let query = query.trim();
    let pick = |id: &str| filters.get(id).filter(|v| !v.is_empty() && *v != "all");
    if legacy {
        if !query.is_empty() {
            return Some(format!("{base}/search/story/{}?page={page}", legacy_query(query)));
        }
        let mut url = format!("{base}/genre");
        if let Some(genre) = pick("genre") {
            url.push('/');
            url.push_str(&encode(genre));
        }
        let sort = filters.get("sort").filter(|s| !s.is_empty()).unwrap_or("latest");
        let status = filters.get("status").filter(|s| !s.is_empty()).unwrap_or("all");
        let id = match (sort, status) {
            ("newest", "all") => "1",
            ("newest", "completed") => "2",
            ("newest", "ongoing") => "3",
            ("latest", "completed") => "5",
            ("latest", "ongoing") => "6",
            ("topview", "all") => "7",
            ("topview", "completed") => "8",
            ("topview", "ongoing") => "9",
            _ => "4",
        };
        return Some(format!("{url}?filter={id}&page={page}"));
    }
    if !query.is_empty() {
        return Some(format!("{base}/search?q={}&page={page}", encode(query)));
    }
    let mut params = Vec::new();
    if let Some(status) = pick("status") {
        params.push(format!("status={}", encode(status)));
    }
    if let Some(genre) = pick("genre") {
        params.push(format!("genres={}", encode(genre)));
    }
    let sort = filters.get("sort").filter(|s| !s.is_empty());
    if params.is_empty() && sort.is_none_or(|s| s == "latest") {
        return None;
    }
    if let Some(sort) = sort {
        params.push(format!("sort={}", encode(sort)));
    }
    params.push(format!("page={page}"));
    Some(format!("{base}/search?{}", params.join("&")))
}

/// The older design's search slug: lowercase, accents dropped, punctuation as `_`
/// (the site's own `change_alias`).
pub fn legacy_query(query: &str) -> String {
    const ACCENTS: &[(&str, char)] = &[
        ("àáạảãâầấậẩẫăằắặẳẵ", 'a'),
        ("èéẹẻẽêềếệểễ", 'e'),
        ("ìíịỉĩ", 'i'),
        ("òóọỏõôồốộổỗơờớợởỡ", 'o'),
        ("ùúụủũưừứựửữ", 'u'),
        ("ỳýỵỷỹ", 'y'),
        ("đ", 'd'),
    ];
    let mut out = String::new();
    for c in query.to_lowercase().chars() {
        let c = ACCENTS.iter().find(|(set, _)| set.contains(c)).map_or(c, |(_, plain)| *plain);
        if "!@%^*()+=<>?/,.:;'\" &#[]~-$_".contains(c) {
            if !out.ends_with('_') {
                out.push('_');
            }
        } else {
            out.push(c);
        }
    }
    encode(out.trim_matches('_'))
}

// ---- lists -----------------------------------------------------------------------

/// A series' slug from its key or address, as the chapter API wants it.
pub fn slug_of(key: &str) -> String {
    last_segment(key).unwrap_or_default()
}

/// Some lists link series by an id (`ab123456`) that the chapter API doesn't know;
/// the site's slug is then the title, lowercased and hyphenated.
fn series_slug(href: &str, title: &str) -> String {
    let slug = last_segment(href).unwrap_or_default();
    let bytes = slug.as_bytes();
    let id_like =
        bytes.len() > 2 && bytes[..2].iter().all(u8::is_ascii_lowercase) && bytes[2..].iter().all(u8::is_ascii_digit);
    if !id_like {
        return slug;
    }
    let mut out = String::new();
    for c in title.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if (c.is_whitespace() || c == '-') && !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}

fn cover(site: &Site, item: ElementRef<'_>) -> Option<String> {
    let img = item.select_first("img").ok().flatten()?;
    ["data-src", "src"].iter().find_map(|a| {
        let v = img.attr(a)?.trim();
        (!v.is_empty() && !v.starts_with("data:"))
            .then(|| if v.starts_with("//") { format!("https:{v}") } else { site.url(v) })
    })
}

pub fn parse_list(site: &Site, body: &str) -> Result<MangaPage> {
    let doc = Html::parse_document(body);
    let mut items: Vec<MangaEntry> = Vec::new();
    let cards = doc.select_all(
        "div.grid > div.group, div.truyen-list > div.list-truyen-item-wrap, div.comic-list > .list-comic-item-wrap, \
         div.list-truyen-item-wrap, div.list-comic-item-wrap, .panel_story_list .story_item",
    )?;
    for card in cards {
        let Some(link) = card.select_first("h3 a")? else { continue };
        let Some(href) = link.attr("href") else { continue };
        let title = link.text_trimmed();
        let slug = series_slug(href, &title);
        if slug.is_empty() || title.is_empty() {
            continue;
        }
        let key = format!("/manga/{slug}");
        if items.iter().any(|i| i.key == key) {
            continue;
        }
        items.push(MangaEntry { key, title, cover_url: cover(site, card) });
    }
    Ok(MangaPage { items, has_next: has_next(&doc) })
}

fn has_next(doc: &Html) -> bool {
    // Newer design: a "Next" link in the pagination bar.
    let modern = doc
        .select_all("nav[aria-label=Pagination] a")
        .unwrap_or_default()
        .into_iter()
        .any(|a| a.attr("aria-label").is_some_and(|l| l.contains("Next")) || a.text_trimmed().contains("Next"));
    // Older design: a link after the current page that isn't "Last".
    let legacy = doc
        .select_all(
            ".page_select + a[href], a.page-select + a, a.page_select + a, div.group-page a:not([href]) + a, \
             div.group_page a:not([href]) + a",
        )
        .unwrap_or_default()
        .into_iter()
        .any(|a| {
            let class = a.attr("class").unwrap_or_default();
            !class.contains("page_last") && !class.contains("page-last") && !a.text_trimmed().starts_with("Last")
        });
    modern || legacy
}

// ---- series ----------------------------------------------------------------------

/// The element after `el` among its siblings.
fn next_element(el: ElementRef<'_>) -> Option<ElementRef<'_>> {
    el.next_siblings().find_map(ElementRef::wrap)
}

/// Text after a "Label :" prefix.
fn after_colon(text: &str) -> String {
    text.split_once(':').map_or(text, |(_, v)| v).trim().to_owned()
}

fn split_names(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in text.split([',', ';', '-']).map(str::trim).filter(|p| !p.is_empty()) {
        if !part.eq_ignore_ascii_case("updating") && !out.iter().any(|o| o == part) {
            out.push(part.to_owned());
        }
    }
    out
}

pub fn parse_details(site: &Site, body: &str, key: &str) -> Result<MangaDetails> {
    let doc = Html::parse_document(body);
    // Newer design: the header block that holds the <h1>.
    let modern = doc
        .select_all("div.relative.overflow-hidden")?
        .into_iter()
        .find(|d| d.select_first("h1").ok().flatten().is_some());
    let legacy = doc.select_first("div.manga-info-top, div.panel-story-info")?;
    let info = modern.or(legacy);

    let title = info
        .and_then(|i| i.select_first("h1, h2").ok().flatten())
        .and_then(clean_text)
        .or_else(|| doc.meta("og:title"))
        .ok_or_else(|| PluginError::parse("series title not found"))?;

    let (mut authors, mut status, mut genres) = (Vec::new(), PublishStatus::Unknown, Vec::new());
    if let Some(info) = modern {
        for span in info.select_all("aside span")? {
            let label = own_text(span).to_lowercase();
            let Some(value) = next_element(span) else { continue };
            if label.contains("author") {
                let links: Vec<String> = value.select_all("a")?.into_iter().filter_map(clean_text).collect();
                authors = if links.is_empty() { split_names(&value.text_trimmed()) } else { links };
            } else if label.contains("status") {
                status = parse_status(&value.text_trimmed());
            }
        }
        for a in info.select_all("a[href*='/genre/']")? {
            if let Some(g) = clean_text(a)
                && !genres.contains(&g)
            {
                genres.push(g);
            }
        }
    } else if let Some(info) = legacy {
        // Mangakakalot: <li>Author(s) : …</li>; Manganato: a table of label and value cells.
        for row in info.select_all("li, tr")? {
            let cells = row.select_all("td")?;
            let (label, value) = match cells.as_slice() {
                [label, value, ..] => (label.text_trimmed().to_lowercase(), *value),
                _ => (row.text_trimmed().to_lowercase(), row),
            };
            if label.contains("author") {
                authors = split_names(&after_colon(&value.text_trimmed()));
            } else if label.contains("status") {
                status = parse_status(&after_colon(&value.text_trimmed()));
            } else if label.contains("genre") {
                genres = value.select_all("a")?.into_iter().filter_map(clean_text).collect();
            }
        }
    }

    let mut description = String::new();
    if let Some(d) =
        doc.select_first("div.prose-summary, div#noidungm, div#panel-story-info-description, div#contentBox")?
    {
        // Leave out the "… summary:" heading inside the box.
        let mut parts = Vec::new();
        for node in d.children() {
            if let Some(text) = node.value().as_text() {
                parts.push(text.to_string());
            } else if let Some(el) = ElementRef::wrap(node)
                && !matches!(el.value().name(), "h2" | "h3")
            {
                parts.push(el.text().collect::<String>());
            }
        }
        description =
            parts.iter().map(|p| collapse_whitespace(p)).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n\n");
        if let Some(rest) = description.strip_prefix("Description :") {
            description = rest.trim().to_owned();
        }
    }
    let alt = match modern {
        Some(info) => info.select_first("h1 + p")?,
        None => doc.select_first(".story-alternative, h2.story-alternative")?,
    }
    .map(|p| own_text(p).trim_start_matches("Alternative").trim().trim_start_matches(':').trim().to_owned())
    .filter(|a| !a.is_empty());
    if let Some(alt) = alt {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str(&format!("Other names: {alt}"));
    }

    let cover = doc
        .select_first("div.manga-info-pic img, span.info-image img")?
        .or_else(|| modern.and_then(|m| m.select_first("img").ok().flatten()))
        .and_then(|img| img.attr("src").map(|s| site.url(s.trim())))
        .or_else(|| doc.meta("og:image"));

    Ok(MangaDetails {
        key: key.to_owned(),
        title,
        cover_url: cover,
        url: Some(site.url(key)),
        description: Some(description).filter(|d| !d.is_empty()),
        authors,
        artists: Vec::new(),
        genres,
        status,
    })
}

// ---- chapters --------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ApiResponse {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    data: Option<ApiData>,
}

#[derive(Deserialize)]
struct ApiData {
    #[serde(default)]
    chapters: Vec<ApiChapter>,
}

#[derive(Deserialize)]
struct ApiChapter {
    #[serde(default)]
    chapter_name: Option<String>,
    #[serde(default)]
    chapter_slug: Option<String>,
    #[serde(default)]
    chapter_num: Option<Value>,
    #[serde(default)]
    updated_at: Option<String>,
}

pub fn api_chapters(site: &Site, slug: &str, reply: ApiResponse, now: i64) -> Vec<ChapterEntry> {
    if !reply.success {
        return Vec::new();
    }
    let mut out: Vec<ChapterEntry> = Vec::new();
    for c in reply.data.map(|d| d.chapters).unwrap_or_default() {
        let (Some(name), Some(chapter)) = (c.chapter_name, c.chapter_slug) else { continue };
        let key = format!("/manga/{slug}/{chapter}");
        if out.iter().any(|o| o.key == key) {
            continue;
        }
        let number = match c.chapter_num {
            Some(Value::Number(n)) => n.as_f64(),
            Some(Value::String(s)) => s.trim().parse().ok(),
            _ => None,
        }
        .filter(|n| *n >= 0.0)
        .or_else(|| parse_chapter_number(&name));
        out.push(ChapterEntry {
            url: Some(site.url(&key)),
            number,
            title: Some(name.trim().to_owned()).filter(|n| !n.is_empty()),
            uploaded_at: c.updated_at.as_deref().and_then(|d| parse_time(d, now)),
            key,
        });
    }
    out
}

/// The chapter list on an older series page, for mirrors without the API.
pub fn parse_chapter_list(site: &Site, body: &str, now: i64) -> Vec<ChapterEntry> {
    let doc = Html::parse_document(body);
    let mut out: Vec<ChapterEntry> = Vec::new();
    for row in doc.select_all("div.chapter-list div.row, ul.row-content-chapter li").unwrap_or_default() {
        let Some(link) = row.select_first("a").ok().flatten() else { continue };
        let Some(href) = link.attr("href").map(str::trim).filter(|h| !h.is_empty()) else { continue };
        let key = site.key(href);
        if out.iter().any(|c| c.key == key) {
            continue;
        }
        let title = clean_text(link);
        let date = row
            .select_first("span.chapter-time, span:last-child")
            .ok()
            .flatten()
            .and_then(|s| s.attr("title").map(str::to_owned).or_else(|| Some(s.text_trimmed())));
        out.push(ChapterEntry {
            url: Some(site.url(&key)),
            number: title.as_deref().and_then(parse_chapter_number),
            title,
            uploaded_at: date.and_then(|d| parse_time(&d, now)),
            key,
        });
    }
    out
}

/// "2025-01-31 10:20:30" or "2025-01-31T10:20:30.000Z" (UTC), "Jan 31,2025 10:20",
/// or "3 days ago".
pub fn parse_time(text: &str, now: i64) -> Option<i64> {
    let t = text.trim();
    let numbers: Vec<i64> =
        t.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
    if numbers.first().is_some_and(|y| *y > 1000) && numbers.len() >= 3 {
        let n = |i: usize| numbers.get(i).copied().unwrap_or(0);
        let day = noctra_template_kit::parse_date(&format!("{:04}-{:02}-{:02}", n(0), n(1), n(2)), now)?;
        return Some(day + n(3) * 3600 + n(4) * 60 + n(5));
    }
    // "Jan 31,2025 10:20": the date part, then the time.
    let (date, time) = match t.rsplit_once(' ') {
        Some((d, time)) if time.contains(':') => (d.replace(',', ", "), Some(time)),
        _ => (t.replace(',', ", "), None),
    };
    let day = noctra_template_kit::parse_date(&collapse_whitespace(&date), now)?;
    let secs = time
        .and_then(|time| {
            let (h, m) = time.split_once(':')?;
            Some(h.parse::<i64>().ok()? * 3600 + m.parse::<i64>().ok()? * 60)
        })
        .unwrap_or(0);
    Some(day + secs)
}

// ---- pages -----------------------------------------------------------------------

/// The strings of a script array such as `var cdns = ["https:\/\/cdn.example.com/"]`.
fn script_array(body: &str, name: &str) -> Vec<String> {
    let mut from = 0;
    while let Some(i) = body[from..].find(name) {
        let start = from + i + name.len();
        from = start;
        let rest = body[start..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        let Some(rest) = rest.trim_start().strip_prefix('[') else { continue };
        let Some(end) = rest.find(']') else { continue };
        return rest[..end]
            .split(',')
            .map(|s| s.trim().trim_matches(['"', '\'']).replace("\\/", "/"))
            .filter(|s| !s.is_empty())
            .collect();
    }
    Vec::new()
}

pub fn parse_pages(site: &Site, body: &str) -> Vec<String> {
    let doc = Html::parse_document(body);
    let img_srcs = |css: &str| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for img in doc.select_all(css).unwrap_or_default() {
            let Some(src) = img.attr("data-src").or_else(|| img.attr("src")).map(str::trim) else { continue };
            if src.is_empty() || src.starts_with("data:") {
                continue;
            }
            let url = if src.starts_with("//") { format!("https:{src}") } else { site.url(src) };
            if !out.contains(&url) {
                out.push(url);
            }
        }
        out
    };
    let paged = img_srcs("div[data-page] > img");
    if !paged.is_empty() {
        return paged;
    }
    let cdns: Vec<String> = script_array(body, "cdns").into_iter().chain(script_array(body, "backupImage")).collect();
    let images = script_array(body, "chapterImages");
    if let (Some(cdn), false) = (cdns.first(), images.is_empty()) {
        let cdn = cdn.trim_end_matches('/');
        let cdn = if cdn.starts_with("//") { format!("https:{cdn}") } else { cdn.to_owned() };
        return images
            .iter()
            .map(|path| {
                if path.starts_with("http://") || path.starts_with("https://") {
                    path.clone()
                } else {
                    format!("{cdn}/{}", path.trim_start_matches('/'))
                }
            })
            .collect();
    }
    img_srcs("div.container-chapter-reader > img")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn site() -> Site {
        Site::new("https://www.mangagoku.com", BTreeMap::new())
    }

    #[test]
    fn modern_list() {
        let html = r#"<div class="grid"><div class="group"><a href="/manga/solo-leveling"><img src="https://cdn.example.com/c.webp"></a>
            <h3><a href="https://www.mangagoku.com/manga/solo-leveling">Solo Leveling</a></h3></div>
            <div class="group"><h3><a href="/manga/ab123456">One Piece: Ace's Story</a></h3></div></div>
            <nav aria-label="Pagination"><a href="?page=1">1</a><a href="?page=2" aria-label="Next page">›</a></nav>"#;
        let page = parse_list(&site(), html).unwrap();
        assert!(page.has_next);
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].key, "/manga/solo-leveling");
        assert_eq!(page.items[0].cover_url.as_deref(), Some("https://cdn.example.com/c.webp"));
        assert_eq!(page.items[1].key, "/manga/one-piece-aces-story");
    }

    #[test]
    fn legacy_list() {
        let html = r#"<div class="truyen-list"><div class="list-truyen-item-wrap"><a class="list-story-item" href="https://www.mangabats.com/manga/martial-peak"><img src="https://img.example.com/m.jpg"></a>
            <h3><a href="https://www.mangabats.com/manga/martial-peak" data-id="1">Martial Peak</a></h3></div></div>
            <div class="group_page"><a class="page_blue" href="?page=1">First(1)</a><a class="page_select">1</a><a href="?page=2">2</a><a class="page_blue page_last" href="?page=99">Last(99)</a></div>"#;
        let page = parse_list(&site(), html).unwrap();
        assert!(page.has_next);
        assert_eq!(page.items[0].key, "/manga/martial-peak");
        let last = r#"<div class="group_page"><a href="?page=98">98</a><a class="page_select">99</a><a class="page_blue page_last" href="?page=99">Last(99)</a></div>"#;
        assert!(!parse_list(&site(), last).unwrap().has_next);
    }

    #[test]
    fn search_urls() {
        let base = "https://x.com";
        let none = Filters::default();
        assert_eq!(
            search_url(base, false, "solo leveling", 2, &none).unwrap(),
            "https://x.com/search?q=solo+leveling&page=2"
        );
        assert_eq!(
            search_url(base, true, "Solo Leveling: Ragnarök!", 1, &none).unwrap(),
            "https://x.com/search/story/solo_leveling_ragnar%C3%B6k?page=1"
        );
        assert_eq!(search_url(base, false, "", 1, &none), None);
        let f = Filters::default().with("genre", &["action"]).with("status", &["ongoing"]).with("sort", &["views"]);
        assert_eq!(
            search_url(base, false, "", 3, &f).unwrap(),
            "https://x.com/search?status=ongoing&genres=action&sort=views&page=3"
        );
        let f = Filters::default().with("genre", &["action"]).with("status", &["completed"]).with("sort", &["topview"]);
        assert_eq!(search_url(base, true, "", 1, &f).unwrap(), "https://x.com/genre/action?filter=8&page=1");
        assert_eq!(filter_list(false).len(), 3);
    }

    #[test]
    fn modern_details() {
        let html = r#"<div class="relative overflow-hidden"><img src="https://cdn.example.com/cover.webp">
            <h1>Solo Leveling</h1><p>Alternative : 나 혼자만 레벨업</p>
            <aside><span>Author</span><span><a>Chugong</a>, <a>Dubu</a></span>
            <span>Status</span><span>Completed</span></aside>
            <a href="/genre/action">Action</a><a href="/genre/fantasy">Fantasy</a></div>
            <div class="prose-summary"><h2>Solo Leveling summary</h2><p>10 years ago, after the Gate…</p></div>"#;
        let d = parse_details(&site(), html, "/manga/solo-leveling").unwrap();
        assert_eq!(d.title, "Solo Leveling");
        assert_eq!(d.authors, ["Chugong", "Dubu"]);
        assert_eq!(d.status, PublishStatus::Completed);
        assert_eq!(d.genres, ["Action", "Fantasy"]);
        assert_eq!(d.cover_url.as_deref(), Some("https://cdn.example.com/cover.webp"));
        assert_eq!(d.description.as_deref(), Some("10 years ago, after the Gate…\n\nOther names: 나 혼자만 레벨업"));
    }

    #[test]
    fn legacy_details() {
        let kakalot = r#"<div class="manga-info-pic"><img src="https://img.example.com/c.jpg"></div>
            <div class="manga-info-top"><ul class="manga-info-text"><li><h1>Martial Peak</h1><h2 class="story-alternative">Alternative : Wu Lian Dian Feng</h2></li>
            <li>Author(s) : <a>Momo</a></li><li>Status : Ongoing</li>
            <li class="genres">Genres : <a>Action</a>, <a>Martial arts</a></li></ul></div>
            <div id="noidungm"><h2><p>Martial Peak summary:</p></h2>The journey to the peak…</div>"#;
        let d = parse_details(&site(), kakalot, "/manga/martial-peak").unwrap();
        assert_eq!(d.title, "Martial Peak");
        assert_eq!(d.authors, ["Momo"]);
        assert_eq!(d.status, PublishStatus::Ongoing);
        assert_eq!(d.genres, ["Action", "Martial arts"]);
        assert_eq!(d.description.as_deref(), Some("The journey to the peak…\n\nOther names: Wu Lian Dian Feng"));
        let nato = r#"<div class="panel-story-info"><span class="info-image"><img src="/c.jpg"></span><div class="story-info-right"><h1>Berserk</h1>
            <table class="variations-tableInfo"><tr><td class="table-label">Author(s) :</td><td class="table-value"><a>Miura Kentaro</a></td></tr>
            <tr><td class="table-label">Status :</td><td class="table-value">Completed</td></tr>
            <tr><td class="table-label">Genres :</td><td class="table-value"><a>Action</a> - <a>Horror</a></td></tr></table></div></div>
            <div id="panel-story-info-description"><h3>Description :</h3>Guts, a former mercenary…</div>"#;
        let d = parse_details(&site(), nato, "/manga/berserk").unwrap();
        assert_eq!(d.authors, ["Miura Kentaro"]);
        assert_eq!(d.status, PublishStatus::Completed);
        assert_eq!(d.genres, ["Action", "Horror"]);
        assert_eq!(d.cover_url.as_deref(), Some("https://www.mangagoku.com/c.jpg"));
        assert_eq!(d.description.as_deref(), Some("Guts, a former mercenary…"));
    }

    #[test]
    fn chapters_from_api() {
        let json = r#"{"success":true,"data":{"chapters":[
            {"chapter_name":"Chapter 200.5","chapter_slug":"chapter-200-5","chapter_num":200.5,"updated_at":"2025-01-31 10:20:30"},
            {"chapter_name":"Chapter 1","chapter_slug":"chapter-1","chapter_num":"1","updated_at":"2024-01-01T00:00:00.000Z"}]}}"#;
        let reply: ApiResponse = serde_json::from_str(json).unwrap();
        let c = api_chapters(&site(), "solo-leveling", reply, 1_800_000_000);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].key, "/manga/solo-leveling/chapter-200-5");
        assert_eq!(c[0].number, Some(200.5));
        assert_eq!(c[0].uploaded_at, Some(1_738_318_830));
        assert_eq!(c[1].number, Some(1.0));
        assert_eq!(c[1].uploaded_at, Some(1_704_067_200));
        let failed: ApiResponse = serde_json::from_str(r#"{"success":false,"data":null}"#).unwrap();
        assert!(api_chapters(&site(), "x", failed, 0).is_empty());
    }

    #[test]
    fn chapters_from_page() {
        let html = r#"<ul class="row-content-chapter"><li class="a-h"><a class="chapter-name" href="https://www.mangagoku.com/manga/berserk/chapter-380">Chapter 380</a>
            <span class="chapter-time" title="Jan 31,2025 10:20">Jan 31,25</span></li></ul>"#;
        let c = parse_chapter_list(&site(), html, 1_800_000_000);
        assert_eq!(c[0].key, "/manga/berserk/chapter-380");
        assert_eq!(c[0].number, Some(380.0));
        assert_eq!(c[0].uploaded_at, Some(1_738_318_800));
    }

    #[test]
    fn pages_from_script() {
        let html = r#"<script>var cdns = ["https:\/\/imgs-2.example.com\/", "https:\/\/backup.example.com\/"];
            var chapterImages = ["\/manga\/a\/1.webp","manga\/a\/2.webp"];</script>"#;
        assert_eq!(
            parse_pages(&site(), html),
            ["https://imgs-2.example.com/manga/a/1.webp", "https://imgs-2.example.com/manga/a/2.webp"]
        );
        let imgs = r#"<div class="container-chapter-reader"><img src="https://v1.example.com/1.jpg"><img src="https://v1.example.com/2.jpg"></div>"#;
        assert_eq!(parse_pages(&site(), imgs).len(), 2);
        let paged = r#"<div data-page="1"><img src="https://p.example.com/1.webp"></div>"#;
        assert_eq!(parse_pages(&site(), paged), ["https://p.example.com/1.webp"]);
    }
}
