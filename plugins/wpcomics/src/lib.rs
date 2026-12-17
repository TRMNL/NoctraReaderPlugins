//! WPComics: one reader for every site built on the WPComics theme, used by NetTruyen,
//! NhatTruyen and other Vietnamese comic sites.
//!
//! This is a template plugin. The app installs a copy per site, and the site's address
//! and settings come from the host through [`noctra_plugin_sdk::site`]. The settings are
//! the ones Keiyoushi's WPComics extensions use (see `tools/keiyoushi_sites.py`):
//!
//! | Option | Meaning |
//! |---|---|
//! | `popular_path` | The popular list, `hot` by default. |
//! | `search_path` | The search and genre pages, `tim-truyen` by default. |
//! | `manga_path` | The series directory, used by the chapter list API (`truyen-tranh`). |
//! | `chapter_api` | `true` when chapters come from `ComicService.asmx/ChapterList`. |
//! | `sort` | `nettruyen` for NetTruyen's sort orders. |
//! | `gmt_offset` | The site's time zone for chapter times, `+0500` by default. |
//!
//! Series and chapter keys are paths on the site.

use noctra_plugin_sdk::prelude::*;
use noctra_template_kit::{Site, clean_text, encode, last_segment, select_filter};
use serde::Deserialize;

const EXAMPLE: &str = "https://example.com";

pub struct WpComics {
    site: Site,
}

impl Source for WpComics {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "wpcomics".into(),
            name: "WPComics".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            base_url: Site::current(EXAMPLE).base,
            lang: "all".into(),
            nsfw: false,
            supports_latest: true,
        }
    }

    fn new() -> Self {
        Self { site: Site::current(EXAMPLE) }
    }

    fn popular(&self, page: u32) -> Result<MangaPage> {
        let path = self.site.option("popular_path").unwrap_or("hot").trim_matches('/').to_owned();
        self.list(&format!("{}/{path}{}", self.site.base, page_suffix(page, '?')))
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        self.list(&format!("{}/{}", self.site.base, page_suffix(page, '?')))
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        self.filtered_search(query, page, &Filters::default())
    }

    fn filters(&self) -> Result<Vec<Filter>> {
        let genres = self
            .get(&format!("{}/{}", self.site.base, self.search_path()))
            .map(|b| parse_genres(&b))
            .unwrap_or_default();
        Ok(filter_list(self.site.option("sort") == Some("nettruyen"), genres))
    }

    fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
        self.list(&search_url(&self.site.base, &self.search_path(), query, page, filters))
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        parse_details(&self.site, &self.get(&self.site.url(key))?, key)
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        let now = noctra_plugin_sdk::now();
        let offset = tz_offset(self.site.option("gmt_offset").unwrap_or("+0500"));
        if self.site.flag("chapter_api", false) {
            let slug = key.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
            let url = format!("{}/Comic/Services/ComicService.asmx/ChapterList?slug={}", self.site.base, encode(slug));
            let reply: ChapterList = http::get(url)
                .header("Referer", self.site.url(key))
                .header("X-Requested-With", "XMLHttpRequest")
                .header("Accept", "application/json")
                .json()?;
            let dir = self.site.option("manga_path").unwrap_or("truyen-tranh").trim_matches('/').to_owned();
            return Ok(reply
                .data
                .into_iter()
                .map(|c| {
                    let key = format!("/{dir}/{slug}/{}", c.chapter_slug);
                    ChapterEntry {
                        url: Some(self.site.url(&key)),
                        number: c.chapter_num.filter(|n| *n >= 0.0).or_else(|| parse_chapter_number(&c.chapter_name)),
                        title: Some(c.chapter_name.trim().to_owned()).filter(|n| !n.is_empty()),
                        uploaded_at: c.updated_at.as_deref().and_then(|d| parse_time(d, now, 7 * 3600)),
                        key,
                    }
                })
                .collect());
        }
        Ok(parse_chapters(&self.site, &self.get(&self.site.url(key))?, now, offset))
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        let url = self.site.url(chapter_key);
        let urls = parse_pages(&self.site, &self.get(&url)?);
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

export_source!(WpComics);

#[derive(Deserialize)]
struct ChapterList {
    #[serde(default)]
    data: Vec<ApiChapter>,
}

#[derive(Deserialize)]
struct ApiChapter {
    #[serde(default)]
    chapter_name: String,
    chapter_slug: String,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    chapter_num: Option<f64>,
}

impl WpComics {
    fn search_path(&self) -> String {
        self.site.option("search_path").unwrap_or("tim-truyen").trim_matches('/').to_owned()
    }

    fn get(&self, url: &str) -> Result<String> {
        Ok(http::get(url).header("Referer", format!("{}/", self.site.base)).send()?.text().to_owned())
    }

    fn list(&self, url: &str) -> Result<MangaPage> {
        parse_list(&self.site, &self.get(url)?)
    }
}

fn page_suffix(page: u32, sep: char) -> String {
    if page > 1 { format!("{sep}page={page}") } else { String::new() }
}

pub fn search_url(base: &str, search_path: &str, query: &str, page: u32, filters: &Filters) -> String {
    let mut url = format!("{base}/{search_path}");
    if let Some(genre) = filters.get("genre") {
        url.push('/');
        url.push_str(&encode(genre.trim_matches('/')));
    }
    let mut params = Vec::new();
    if let Some(status) = filters.get("status") {
        params.push(format!("status={}", encode(status)));
    }
    if let Some(sort) = filters.get("sort") {
        params.push(format!("sort={}", encode(sort)));
    }
    params.push(format!("keyword={}", encode(query.trim())));
    params.push(format!("page={page}"));
    format!("{url}?{}", params.join("&"))
}

pub fn filter_list(nettruyen_sort: bool, genres: Vec<FilterOption>) -> Vec<Filter> {
    let mut out =
        vec![select_filter("status", "Status", &[("", "All"), ("1", "Ongoing"), ("2", "Completed")], Some(""))];
    if nettruyen_sort {
        out.push(select_filter(
            "sort",
            "Sort by",
            &[
                ("", "Recently updated"),
                ("15", "New"),
                ("10", "Top all time"),
                ("11", "Top this month"),
                ("12", "Top this week"),
                ("13", "Top today"),
                ("19", "Most followed (top)"),
                ("20", "Follows"),
                ("25", "Comments"),
                ("30", "Chapters"),
            ],
            Some(""),
        ));
    }
    if !genres.is_empty() {
        let mut options = vec![FilterOption::new("", "All")];
        options.extend(genres);
        out.push(Filter::Select { id: "genre".into(), name: "Genre".into(), options, default: Some(String::new()) });
    }
    out
}

pub fn parse_genres(body: &str) -> Vec<FilterOption> {
    let doc = Html::parse_document(body);
    let mut out: Vec<FilterOption> = Vec::new();
    for a in doc.select_all(".genres ul.nav li:not(.active) a").unwrap_or_default() {
        let (Some(slug), Some(name)) = (a.attr("href").and_then(last_segment), clean_text(a)) else { continue };
        if !out.iter().any(|o| o.id == slug) {
            out.push(FilterOption::new(slug, name));
        }
    }
    out
}

/// The first image address in `data-original`, `data-src` or `src` that is a real URL.
fn image(site: &Site, img: ElementRef<'_>) -> Option<String> {
    ["data-original", "data-src", "src"].iter().find_map(|attr| {
        let v = img.attr(attr)?.trim();
        let url = if v.starts_with("//") { format!("https:{v}") } else { site.url(v) };
        (!v.is_empty() && (url.starts_with("http://") || url.starts_with("https://"))).then_some(url)
    })
}

pub fn parse_list(site: &Site, body: &str) -> Result<MangaPage> {
    let doc = Html::parse_document(body);
    let mut items: Vec<MangaEntry> = Vec::new();
    for item in doc.select_all("div.items div.item")? {
        let Some(link) = item.select_first("h3 a")? else { continue };
        let Some(href) = link.attr("href") else { continue };
        let key = site.key(href);
        if items.iter().any(|i| i.key == key) {
            continue;
        }
        let cover = item.select_first("div.image img")?.and_then(|i| image(site, i));
        items.push(MangaEntry { key, title: link.text_trimmed(), cover_url: cover });
    }
    let has_next = doc.select_first("a.next-page, a[rel=next]")?.is_some();
    Ok(MangaPage { items, has_next })
}

pub fn parse_details(site: &Site, body: &str, key: &str) -> Result<MangaDetails> {
    let doc = Html::parse_document(body);
    let title = doc
        .select_first("h1.title-detail")?
        .and_then(clean_text)
        .or_else(|| doc.meta("og:title"))
        .ok_or_else(|| PluginError::parse("series title not found"))?;
    let info = doc.select_first("article#item-detail")?.unwrap_or_else(|| doc.root_element());
    let author = info.select_first("li.author p.col-xs-8")?.and_then(clean_text);
    let status = info.select_first("li.status p.col-xs-8")?.map(|s| status(&s.text_trimmed())).unwrap_or_default();
    let genres = info.select_all("li.kind p.col-xs-8 a")?.into_iter().filter_map(clean_text).collect();
    let cover = info.select_first("div.col-image img")?.and_then(|i| image(site, i)).or_else(|| doc.meta("og:image"));
    let mut paragraphs: Vec<String> =
        info.select_all("div.detail-content div.shortened > *")?.into_iter().filter_map(clean_text).collect();
    if paragraphs.is_empty() {
        paragraphs = info.select_all("div.detail-content p")?.into_iter().filter_map(clean_text).collect();
    }
    if let Some(other) = info.select_first("h2.other-name")?.and_then(clean_text) {
        paragraphs.push(format!("Other names: {other}"));
    }
    Ok(MangaDetails {
        key: key.to_owned(),
        title,
        cover_url: cover,
        url: Some(site.url(key)),
        description: Some(paragraphs.join("\n\n")).filter(|d| !d.is_empty()),
        authors: author.into_iter().filter(|a| !a.eq_ignore_ascii_case("Đang cập nhật")).collect(),
        artists: Vec::new(),
        genres,
        status,
    })
}

fn status(text: &str) -> PublishStatus {
    let has = |words: &[&str]| words.iter().any(|w| text.to_lowercase().contains(&w.to_lowercase()));
    if has(&["Ongoing", "Updating", "Đang tiến hành", "Đang cập nhật", "Đang thực hiện", "Đang ra", "連載中"])
    {
        PublishStatus::Ongoing
    } else if has(&["Complete", "Hoàn thành", "Full", "完結済み"]) {
        PublishStatus::Completed
    } else if has(&["Tạm Ngưng", "Tạm Hoãn"]) {
        PublishStatus::Hiatus
    } else {
        PublishStatus::Unknown
    }
}

pub fn parse_chapters(site: &Site, body: &str, now: i64, offset: i64) -> Vec<ChapterEntry> {
    let doc = Html::parse_document(body);
    let mut out: Vec<ChapterEntry> = Vec::new();
    for row in doc.select_all("div.list-chapter li.row:not(.heading)").unwrap_or_default() {
        let Some(link) = row.select_first("a").ok().flatten() else { continue };
        let Some(href) = link.attr("href").map(str::trim).filter(|h| !h.is_empty()) else { continue };
        let key = site.key(href);
        if out.iter().any(|c| c.key == key) {
            continue;
        }
        let title = clean_text(link);
        let date = row.select_first("div.col-xs-4").ok().flatten().map(|d| d.text_trimmed());
        out.push(ChapterEntry {
            url: Some(site.url(&key)),
            number: title.as_deref().and_then(parse_chapter_number).or_else(|| parse_chapter_number(&key)),
            title,
            uploaded_at: date.and_then(|d| parse_time(&d, now, offset)),
            key,
        });
    }
    out
}

/// `+0700` as seconds east of UTC.
fn tz_offset(s: &str) -> i64 {
    let sign = if s.starts_with('-') { -1 } else { 1 };
    let digits: String = s.chars().filter(char::is_ascii_digit).collect();
    let (h, m) =
        (digits.get(..2).and_then(|h| h.parse::<i64>().ok()), digits.get(2..4).and_then(|m| m.parse::<i64>().ok()));
    sign * (h.unwrap_or(0) * 3600 + m.unwrap_or(0) * 60)
}

/// Chapter times: "3 giờ trước" / "2 days ago", "10:20 - 05/12/2024", "05/12/24",
/// "2024-12-05 10:20:30". `offset` is the site's time zone, seconds east of UTC.
pub fn parse_time(text: &str, now: i64, offset: i64) -> Option<i64> {
    let t = text.trim().to_lowercase();
    if ["ago", "trước", "前"].iter().any(|w| t.contains(w)) {
        let n: i64 = t.split(|c: char| !c.is_ascii_digit()).find(|s| !s.is_empty())?.parse().ok()?;
        let unit = [
            (&["year", "năm"][..], 365 * 86_400),
            (&["month", "tháng", "月"][..], 30 * 86_400),
            (&["week", "tuần", "週間"][..], 7 * 86_400),
            (&["day", "ngày", "日"][..], 86_400),
            (&["hour", "giờ", "時間"][..], 3600),
            (&["minute", "phút", "分"][..], 60),
            (&["second", "giây"][..], 1),
        ]
        .iter()
        .find(|(words, _)| words.iter().any(|w| t.contains(w)))
        .map(|(_, s)| *s)
        .unwrap_or(0);
        return Some(now - n * unit);
    }
    let numbers: Vec<i64> =
        t.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
    let year = |y: i64| if y < 100 { 2000 + y } else { y };
    let (y, mo, d, h, mi, s) = if t.contains('-') && numbers.first().is_some_and(|y| *y > 1000) {
        // 2024-12-05 10:20:30
        let n = |i: usize| numbers.get(i).copied().unwrap_or(0);
        (n(0), n(1), n(2), n(3), n(4), n(5))
    } else if t.contains(':') && numbers.len() >= 5 {
        // 10:20 - 05/12/2024: time, then day/month/year
        (year(numbers[4]), numbers[3], numbers[2], numbers[0], numbers[1], 0)
    } else if numbers.len() >= 3 {
        (year(numbers[2]), numbers[1], numbers[0], 0, 0, 0)
    } else if numbers.len() == 2 {
        // "05/12": this year
        (1970 + now / 31_556_952, numbers[1], numbers[0], 0, 0, 0)
    } else {
        return None;
    };
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let days = noctra_template_kit::parse_date(&format!("{y:04}-{mo:02}-{d:02}"), now)?;
    Some(days + h * 3600 + mi * 60 + s - offset)
}

pub fn parse_pages(site: &Site, body: &str) -> Vec<String> {
    let doc = Html::parse_document(body);
    let mut urls: Vec<String> = Vec::new();
    for img in doc.select_all("div.page-chapter > img, li.blocks-gallery-item img").unwrap_or_default() {
        if let Some(url) = image(site, img)
            && !urls.contains(&url)
        {
            urls.push(url);
        }
    }
    urls
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn site() -> Site {
        Site::new("https://example.com", BTreeMap::new())
    }

    #[test]
    fn list_and_search() {
        let html = r#"<div class="items"><div class="item"><div class="image"><a><img data-original="//cdn.example.com/c.jpg" src=""></a></div>
            <h3><a href="https://example.com/truyen-tranh/solo-12345">Solo Leveling</a></h3></div></div>
            <a class="next-page" href="?page=2">›</a>"#;
        let page = parse_list(&site(), html).unwrap();
        assert!(page.has_next);
        assert_eq!(page.items[0].key, "/truyen-tranh/solo-12345");
        assert_eq!(page.items[0].cover_url.as_deref(), Some("https://cdn.example.com/c.jpg"));
        let f = Filters::default().with("genre", &["action"]).with("status", &["1"]);
        assert_eq!(
            search_url("https://example.com", "tim-truyen", "solo", 2, &f),
            "https://example.com/tim-truyen/action?status=1&keyword=solo&page=2"
        );
    }

    #[test]
    fn genres_and_filters() {
        let html = r#"<div class="genres"><ul class="nav"><li class="active"><a href="/tim-truyen">All</a></li>
            <li><a href="https://example.com/tim-truyen/action/">Action</a></li></ul></div>"#;
        let genres = parse_genres(html);
        assert_eq!(genres, [FilterOption::new("action", "Action")]);
        assert_eq!(filter_list(true, genres).len(), 3);
        assert_eq!(filter_list(false, Vec::new()).len(), 1);
    }

    #[test]
    fn times() {
        let now = 2_000_000_000;
        assert_eq!(parse_time("3 giờ trước", now, 0), Some(now - 3 * 3600));
        assert_eq!(parse_time("2 days ago", now, 0), Some(now - 2 * 86_400));
        // 2024-12-05 10:20 at UTC+7 is 03:20 UTC.
        assert_eq!(parse_time("10:20 - 05/12/2024", now, 7 * 3600), Some(1_733_368_800));
        assert_eq!(parse_time("05/12/24", now, 0), Some(1_733_356_800));
        assert_eq!(parse_time("2024-12-05 10:20:00", now, 7 * 3600), Some(1_733_368_800));
        assert_eq!(tz_offset("+0500"), 18_000);
    }

    #[test]
    fn details_chapters_pages() {
        let html = r#"<h1 class="title-detail">Solo Leveling</h1><article id="item-detail">
            <div class="col-image"><img src="https://example.com/c.jpg"></div>
            <li class="author"><p class="col-xs-8">Chugong</p></li><li class="status"><p class="col-xs-8">Đang tiến hành</p></li>
            <li class="kind"><p class="col-xs-8"><a>Action</a> - <a>Fantasy</a></p></li>
            <div class="detail-content"><p>A hunter.</p></div>
            <div class="list-chapter"><ul><li class="row heading">x</li>
              <li class="row"><div><a href="/truyen-tranh/solo/chuong-2">Chapter 2</a></div><div class="col-xs-4">2 ngày trước</div></li></ul></div>
            </article><div class="page-chapter"><img data-src="https://cdn.example.com/1.jpg"></div>"#;
        let d = parse_details(&site(), html, "/truyen-tranh/solo").unwrap();
        assert_eq!(d.status, PublishStatus::Ongoing);
        assert_eq!(d.genres, ["Action", "Fantasy"]);
        let ch = parse_chapters(&site(), html, 2_000_000_000, 0);
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].number, Some(2.0));
        assert_eq!(parse_pages(&site(), html), ["https://cdn.example.com/1.jpg"]);
    }
}
