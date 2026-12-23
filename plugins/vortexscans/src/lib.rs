//! Vortex Scans source.
//!
//! The site (December 2026) runs on the Iken theme: a JavaScript front end over a
//! JSON API on `api.vortexscans.org`. This plugin talks to the API directly:
//!
//! * `GET /api/query?page=N&perPage=18&searchTerm=Q&orderBy=…` lists series.
//! * `GET /api/post?postSlug=<slug>` is one series with its chapters.
//! * `GET /api/chapters?postId=<id>` is the full chapter list, for series whose
//!   `post` response holds fewer chapters than `totalChapterCount`.
//! * `/series/<slug>/<chapter>` is a chapter's web page, with its page images as
//!   `img[data-reader-page-image]` (December 2026: `/api/chapter` now needs sign-in).
//! * `GET /api/chapter?chapterId=<id>` is one chapter with its page images, used
//!   only when the web page has none, to tell locked chapters apart.
//! * `GET /api/genres` lists the genres for the search filter.
//!
//! The site also hosts novels, some listed as comics; they are left out, because
//! they have no page images. Chapters that need coins or are locked are hidden.

use noctra_plugin_sdk::prelude::*;
use noctra_plugin_sdk::text::collapse_whitespace;
use serde::Deserialize;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

const BASE: &str = "https://vortexscans.org";
const API: &str = "https://api.vortexscans.org";
const PER_PAGE: u32 = 18;
/// How many listing pages in a row may hold only novels before giving up.
const MAX_SKIPPED_PAGES: u32 = 5;

pub struct VortexScans;

impl Source for VortexScans {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "vortexscans".into(),
            name: "Vortex Scans".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            base_url: BASE.into(),
            lang: "en".into(),
            nsfw: false,
            supports_latest: true,
        }
    }

    fn new() -> Self {
        Self
    }

    fn popular(&self, page: u32) -> Result<MangaPage> {
        self.list("", page, &Query { order_by: "totalViews", ..Query::default() })
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        self.list("", page, &Query::default())
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        self.list(query, page, &Query::default())
    }

    fn filters(&self) -> Result<Vec<Filter>> {
        // Genres come from the site; the other filters still work without them.
        let genres = api_get(&format!("{API}/api/genres")).and_then(|res| res.json::<Vec<Genre>>()).unwrap_or_default();
        Ok(build_filters(&genres))
    }

    fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
        let genres = filters.included(FILTER_GENRES).join(",");
        let q = Query {
            status: filters.get(FILTER_STATUS).unwrap_or(""),
            series_type: filters.get(FILTER_TYPE).unwrap_or(""),
            order_by: filters.get(FILTER_SORT).unwrap_or("lastChapterAddedAt"),
            direction: filters.get(FILTER_DIRECTION).unwrap_or("desc"),
            genres: &genres,
        };
        self.list(query, page, &q)
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        let post = fetch_post(key)?;
        Ok(post.post.to_details())
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        let post = fetch_post(key)?;
        let slug = post.post.slug.clone();
        let mut chapters = post.post.chapters;
        // Long series: the series response may hold only the newest chapters.
        if post.total_chapter_count.is_some_and(|total| total as usize > chapters.len()) {
            let full = api_get(&format!("{API}/api/chapters?postId={}", post.post.id))
                .and_then(|res| res.json::<ChaptersResponse>());
            if let Ok(full) = full
                && full.post.chapters.len() > chapters.len()
            {
                chapters = full.post.chapters;
            }
        }
        Ok(to_chapter_entries(&slug, chapters))
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        // The site now renders the pages into the chapter's web page, and the
        // `/api/chapter` endpoint answers 401 to readers who aren't signed in.
        let path = chapter_key.split('#').next().unwrap_or(chapter_key);
        let res = http::get(absolute_url(BASE, path)).header("Referer", format!("{BASE}/")).send()?;
        let pages = parse_html_pages(res.text());
        if !pages.is_empty() {
            return Ok(pages);
        }
        // No images in the page: ask the API, which says when a chapter is locked.
        let id = chapter_id(chapter_key)
            .ok_or_else(|| PluginError::parse("no page images found: refresh the chapter list"))?;
        match api_get(&format!("{API}/api/chapter?chapterId={id}")) {
            Ok(res) => parse_pages(res.text()),
            Err(_) => Err(PluginError::parse("no page images found on the chapter page")),
        }
    }
}

export_source!(VortexScans);

/// The listing parameters besides the search term and page.
struct Query<'a> {
    status: &'a str,
    series_type: &'a str,
    order_by: &'a str,
    direction: &'a str,
    genres: &'a str,
}

impl Default for Query<'_> {
    fn default() -> Self {
        Self { status: "", series_type: "", order_by: "lastChapterAddedAt", direction: "desc", genres: "" }
    }
}

thread_local! {
    /// Server pages skipped per listing for holding only novels, so that page N+1
    /// continues after what page N showed. Kept while the plugin stays loaded.
    static SKIPPED: RefCell<HashMap<String, u32>> = RefCell::new(HashMap::new());
    /// Ids of novels, which the listing sometimes labels as comics.
    static NOVEL_IDS: RefCell<Option<HashSet<i64>>> = const { RefCell::new(None) };
}

impl VortexScans {
    fn list(&self, query: &str, page: u32, q: &Query<'_>) -> Result<MangaPage> {
        let mut url = format!(
            "{API}/api/query?perPage={PER_PAGE}&searchTerm={}&seriesStatus={}&seriesType={}&orderBy={}&orderDirection={}",
            encode(query.trim()),
            encode(q.status),
            encode(q.series_type),
            encode(q.order_by),
            encode(q.direction),
        );
        if !q.genres.is_empty() {
            url.push_str(&format!("&genreIds={}", encode(q.genres)));
        }
        let novels = novel_ids();
        let mut skipped = if page == 1 { 0 } else { SKIPPED.with(|s| s.borrow().get(&url).copied().unwrap_or(0)) };
        loop {
            let server_page = page + skipped;
            let res = api_get(&format!("{url}&page={server_page}"))?;
            let listing = parse_listing(res.text(), server_page, &novels)?;
            if !listing.items.is_empty() || !listing.has_next || skipped >= MAX_SKIPPED_PAGES {
                SKIPPED.with(|s| {
                    let mut s = s.borrow_mut();
                    if listing.has_next && skipped > 0 {
                        s.insert(url.clone(), skipped);
                    } else {
                        s.remove(&url);
                    }
                });
                return Ok(listing);
            }
            skipped += 1;
        }
    }
}

/// Novel ids from `/api/posts`, fetched once while the plugin stays loaded. Empty if
/// the request fails: novels are then still caught by their own flags.
fn novel_ids() -> HashSet<i64> {
    if let Some(ids) = NOVEL_IDS.with(|n| n.borrow().clone()) {
        return ids;
    }
    let mut ids = HashSet::new();
    for page in 1..=20 {
        let Ok(res) = api_get(&format!("{API}/api/posts?page={page}&perPage=100")) else { break };
        let Ok(posts) = res.json::<PostsResponse>() else { break };
        let before = ids.len();
        ids.extend(posts.novel_posts.iter().map(|p| p.id));
        if posts.novel_posts.is_empty() || ids.len() == before || ids.len() as i64 >= posts.novel_total_count {
            break;
        }
    }
    NOVEL_IDS.with(|n| *n.borrow_mut() = Some(ids.clone()));
    ids
}

fn api_get(url: &str) -> Result<Response> {
    http::get(url)
        .header("Accept", "application/json, text/plain, */*")
        .header("Origin", BASE)
        .header("Referer", format!("{BASE}/"))
        .send()
}

fn fetch_post(key: &str) -> Result<PostResponse> {
    let slug = series_slug(key).ok_or_else(|| PluginError::parse(format!("not a series: {key}")))?;
    let res = api_get(&format!("{API}/api/post?postSlug={}", encode(slug)))?;
    let post: PostResponse = res.json()?;
    if post.post.is_novel() {
        return Err(PluginError::other("Novels can't be read in Noctra"));
    }
    Ok(post)
}

// ---------------------------------------------------------------------------
// API responses

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchResponse {
    posts: Vec<Post>,
    #[serde(default)]
    total_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PostsResponse {
    #[serde(default)]
    novel_posts: Vec<IdOnly>,
    #[serde(default)]
    novel_total_count: i64,
}

#[derive(Deserialize)]
struct IdOnly {
    id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PostResponse {
    #[serde(default)]
    total_chapter_count: Option<i64>,
    post: Post,
}

#[derive(Deserialize)]
struct ChaptersResponse {
    post: ChaptersPost,
}

#[derive(Deserialize)]
struct ChaptersPost {
    #[serde(default)]
    chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
pub struct Genre {
    id: i64,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Post {
    id: i64,
    slug: String,
    post_title: String,
    #[serde(default)]
    post_content: Option<String>,
    #[serde(default)]
    is_novel: bool,
    #[serde(default)]
    featured_image: Option<String>,
    #[serde(default)]
    alternative_titles: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    series_type: Option<String>,
    #[serde(default)]
    series_status: Option<String>,
    #[serde(default)]
    genres: Vec<Genre>,
    #[serde(default)]
    chapters: Vec<Chapter>,
}

impl Post {
    fn is_novel(&self) -> bool {
        self.is_novel || self.series_type.as_deref().is_some_and(|t| t.eq_ignore_ascii_case("novel"))
    }

    fn key(&self) -> String {
        format!("/series/{}", self.slug)
    }

    fn to_entry(&self) -> MangaEntry {
        MangaEntry { key: self.key(), title: self.post_title.trim().to_owned(), cover_url: self.cover() }
    }

    fn cover(&self) -> Option<String> {
        self.featured_image.as_deref().filter(|s| !s.is_empty()).map(|s| absolute_url(BASE, s).replace(' ', "%20"))
    }

    fn to_details(&self) -> MangaDetails {
        let mut description = self.post_content.as_deref().map(html_to_text).unwrap_or_default();
        if let Some(alt) = self.alternative_titles.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            description.push_str(&format!("\n\nAlternative names: {alt}"));
        }
        let mut genres: Vec<String> = Vec::new();
        match self.series_type.as_deref() {
            Some("MANGA") => genres.push("Manga".into()),
            Some("MANHUA") => genres.push("Manhua".into()),
            Some("MANHWA") => genres.push("Manhwa".into()),
            _ => {}
        }
        for g in &self.genres {
            if !genres.contains(&g.name) {
                genres.push(g.name.clone());
            }
        }
        let names = |s: &Option<String>| {
            s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| vec![s.to_owned()]).unwrap_or_default()
        };
        MangaDetails {
            key: self.key(),
            title: self.post_title.trim().to_owned(),
            cover_url: self.cover(),
            url: Some(format!("{BASE}/series/{}", self.slug)),
            description: Some(description.trim().to_owned()).filter(|d| !d.is_empty()),
            authors: names(&self.author),
            artists: names(&self.artist),
            genres,
            status: match self.series_status.as_deref() {
                Some("ONGOING" | "COMING_SOON" | "MASS_RELEASED") => PublishStatus::Ongoing,
                Some("COMPLETED") => PublishStatus::Completed,
                Some("CANCELLED" | "DROPPED") => PublishStatus::Cancelled,
                Some("HIATUS") => PublishStatus::Hiatus,
                _ => PublishStatus::Unknown,
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chapter {
    id: i64,
    slug: String,
    number: Value,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    is_locked: Option<bool>,
    #[serde(default)]
    is_time_locked: Option<bool>,
    #[serde(default)]
    price: Option<i64>,
    #[serde(default)]
    chapter_purchased: Option<bool>,
}

impl Chapter {
    /// Locked, waiting for a timer, or paid for with coins.
    fn is_locked(&self) -> bool {
        self.is_locked == Some(true)
            || self.is_time_locked == Some(true)
            || (self.chapter_purchased == Some(false) && self.price.unwrap_or(0) != 0)
    }

    fn number_label(&self) -> String {
        match &self.number {
            Value::String(s) => s.trim().to_owned(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        }
    }
}

#[derive(Deserialize)]
struct PageResponse {
    chapter: ChapterPages,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterPages {
    #[serde(default)]
    images: Vec<Image>,
    #[serde(default)]
    is_permanently_locked: bool,
    #[serde(default)]
    is_locked_by_coins: bool,
    #[serde(default)]
    is_short_link_locked: bool,
}

#[derive(Deserialize)]
struct Image {
    url: String,
    #[serde(default)]
    order: Option<i64>,
}

// ---------------------------------------------------------------------------
// Parsing

pub fn parse_listing(body: &str, page: u32, novel_ids: &HashSet<i64>) -> Result<MangaPage> {
    let data: SearchResponse =
        serde_json::from_str(body).map_err(|e| PluginError::parse(format!("series list: {e}")))?;
    let items = data
        .posts
        .iter()
        .filter(|p| !p.is_novel() && !novel_ids.contains(&p.id))
        .map(Post::to_entry)
        .filter(|e| !e.title.is_empty())
        .collect();
    Ok(MangaPage { items, has_next: data.total_count > i64::from(page) * i64::from(PER_PAGE) })
}

pub fn parse_details(body: &str) -> Result<MangaDetails> {
    let data: PostResponse = serde_json::from_str(body).map_err(|e| PluginError::parse(format!("series: {e}")))?;
    Ok(data.post.to_details())
}

pub fn parse_chapters(body: &str) -> Result<Vec<ChapterEntry>> {
    let data: PostResponse = serde_json::from_str(body).map_err(|e| PluginError::parse(format!("series: {e}")))?;
    Ok(to_chapter_entries(&data.post.slug, data.post.chapters))
}

fn to_chapter_entries(series_slug: &str, chapters: Vec<Chapter>) -> Vec<ChapterEntry> {
    let mut seen = HashSet::new();
    let mut out: Vec<ChapterEntry> = chapters
        .into_iter()
        .filter(|c| !c.is_locked() && seen.insert(c.id))
        .map(|c| {
            let label = c.number_label();
            let number = label.parse::<f64>().ok().or_else(|| parse_chapter_number(&label));
            let mut title = format!("Chapter {label}");
            if let Some(t) = c.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                title.push_str(&format!(" - {t}"));
            }
            let path = format!("/series/{series_slug}/{}", c.slug);
            ChapterEntry {
                key: format!("{path}#{}", c.id),
                title: Some(title),
                number,
                uploaded_at: c.created_at.as_deref().and_then(parse_iso_date),
                url: Some(format!("{BASE}{path}")),
            }
        })
        .collect();
    out.sort_by(|a, b| b.number.partial_cmp(&a.number).unwrap_or(std::cmp::Ordering::Equal));
    out
}

pub fn parse_pages(body: &str) -> Result<Vec<PageEntry>> {
    let data: PageResponse = serde_json::from_str(body).map_err(|e| PluginError::parse(format!("chapter: {e}")))?;
    let ch = data.chapter;
    if ch.is_locked_by_coins {
        return Err(PluginError::other("This chapter needs coins on Vortex Scans"));
    }
    if ch.is_short_link_locked || ch.is_permanently_locked {
        return Err(PluginError::other("This chapter is locked on Vortex Scans"));
    }
    let mut images = ch.images;
    images.sort_by_key(|i| i.order.unwrap_or(i64::MAX));
    if images.is_empty() {
        return Err(PluginError::parse("no page images in chapter"));
    }
    Ok(images
        .into_iter()
        .enumerate()
        .map(|(i, img)| PageEntry {
            index: i as u32,
            url: absolute_url(BASE, img.url.trim()).replace(' ', "%20"),
            headers: vec![("Referer".into(), format!("{BASE}/"))],
        })
        .collect())
}

/// Page images from the chapter's web page, in page order.
pub fn parse_html_pages(body: &str) -> Vec<PageEntry> {
    let doc = Html::parse_document(body);
    let Ok(imgs) = doc.select_all("img[data-reader-page-image], .comic-images-wrapper img") else {
        return Vec::new();
    };
    let mut urls: Vec<String> = Vec::new();
    for img in imgs {
        let src = ["src", "data-src", "data-lazy-src"]
            .iter()
            .filter_map(|a| img.attr(a))
            .map(str::trim)
            .find(|s| !s.is_empty() && !s.starts_with("data:"));
        if let Some(src) = src {
            let url = absolute_url(BASE, src).replace(' ', "%20");
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
    }
    urls.into_iter()
        .enumerate()
        .map(|(i, url)| PageEntry { index: i as u32, url, headers: vec![("Referer".into(), format!("{BASE}/"))] })
        .collect()
}

/// `/series/<slug>` (or a full series or chapter URL) to `<slug>`.
fn series_slug(key: &str) -> Option<&str> {
    let path = key.split(['#', '?']).next()?;
    let path = path.strip_prefix(BASE).unwrap_or(path);
    let rest = path.trim_start_matches('/').strip_prefix("series/")?;
    rest.split('/').next().filter(|s| !s.is_empty())
}

/// The chapter id after `#` in a chapter key.
fn chapter_id(key: &str) -> Option<i64> {
    key.rsplit_once('#')?.1.parse().ok()
}

/// Plain text from the HTML description, one line per paragraph or `<br>`.
fn html_to_text(html: &str) -> String {
    let marked = html
        .replace("\r\n", "\n")
        .replace('\n', "<br>")
        .replace("<br>", "\u{1}")
        .replace("<br/>", "\u{1}")
        .replace("<br />", "\u{1}")
        .replace("</p>", "\u{1}</p>");
    let doc = Html::parse_fragment(&marked);
    let text: String = doc.root_element().text().collect();
    text.split('\u{1}').map(collapse_whitespace).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

/// Unix seconds from an ISO 8601 time such as `2026-12-18T09:30:00.000Z`.
fn parse_iso_date(s: &str) -> Option<i64> {
    let s = s.trim();
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    if s.get(4..5)? != "-" || s.get(7..8)? != "-" || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (hour, min, sec) = if matches!(s.get(10..11), Some("T" | " ")) {
        (num(11..13).unwrap_or(0), num(14..16).unwrap_or(0), num(17..19).unwrap_or(0))
    } else {
        (0, 0, 0)
    };
    // Offset such as +07:00 at the end; `Z` or none is UTC.
    let tail = s.get(19..).unwrap_or("");
    let offset = tail
        .rfind(['+', '-'])
        .and_then(|i| {
            let sign = if tail.as_bytes()[i] == b'-' { -1 } else { 1 };
            let digits: String = tail[i + 1..].chars().filter(char::is_ascii_digit).collect();
            let h: i64 = digits.get(0..2)?.parse().ok()?;
            let m: i64 = digits.get(2..4).and_then(|m| m.parse().ok()).unwrap_or(0);
            Some(sign * (h * 3600 + m * 60))
        })
        .unwrap_or(0);
    // Days since 1970-01-01 (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + min * 60 + sec - offset)
}

fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Filters

const FILTER_STATUS: &str = "status";
const FILTER_TYPE: &str = "type";
const FILTER_SORT: &str = "sort";
const FILTER_DIRECTION: &str = "direction";
const FILTER_GENRES: &str = "genres";

fn options(list: &[(&str, &str)]) -> Vec<FilterOption> {
    list.iter().map(|(id, name)| FilterOption::new(*id, *name)).collect()
}

pub fn build_filters(genres: &[Genre]) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Select {
            id: FILTER_SORT.into(),
            name: "Sort".into(),
            options: options(&[
                ("lastChapterAddedAt", "Latest update"),
                ("totalViews", "Popularity"),
                ("createdAt", "Date added"),
                ("chaptersCount", "Chapter count"),
                ("postTitle", "A-Z"),
            ]),
            default: Some("lastChapterAddedAt".into()),
        },
        Filter::Select {
            id: FILTER_DIRECTION.into(),
            name: "Sort direction".into(),
            options: options(&[("desc", "Descending"), ("asc", "Ascending")]),
            default: Some("desc".into()),
        },
        Filter::Select {
            id: FILTER_STATUS.into(),
            name: "Status".into(),
            options: options(&[
                ("", "All"),
                ("ONGOING", "Ongoing"),
                ("COMPLETED", "Completed"),
                ("CANCELLED", "Cancelled"),
                ("DROPPED", "Dropped"),
                ("COMING_SOON", "Coming soon"),
                ("MASS_RELEASED", "Mass released"),
            ]),
            default: Some(String::new()),
        },
        Filter::Select {
            id: FILTER_TYPE.into(),
            name: "Type".into(),
            options: options(&[("", "All"), ("MANGA", "Manga"), ("MANHUA", "Manhua"), ("MANHWA", "Manhwa")]),
            default: Some(String::new()),
        },
    ];
    if !genres.is_empty() {
        filters.push(Filter::Multi {
            id: FILTER_GENRES.into(),
            name: "Genres".into(),
            options: genres.iter().map(|g| FilterOption::new(g.id.to_string(), g.name.clone())).collect(),
            can_exclude: false,
        });
    }
    filters
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shapes follow the Iken API as read by Keiyoushi's extension (December 2026).
    const LISTING: &str = r#"{"posts":[
        {"id":12,"slug":"the-regressed-son","postTitle":"The Regressed Son ","featuredImage":"https://storage.vortexscans.org/upload/series/the regressed son/cover.webp","seriesType":"MANHWA","seriesStatus":"ONGOING"},
        {"id":13,"slug":"a-novel","postTitle":"A Novel","isNovel":true},
        {"id":14,"slug":"typed-novel","postTitle":"Typed Novel","seriesType":"NOVEL"},
        {"id":15,"slug":"listed-as-comic","postTitle":"Listed As Comic","seriesType":"MANHWA"}
      ],"totalCount":40}"#;

    const SERIES: &str = r#"{"totalChapterCount":4,"post":{
        "id":12,"slug":"the-regressed-son","postTitle":"The Regressed Son",
        "postContent":"<p>He went back in time.</p><p>Now he fights.</p>",
        "alternativeTitles":"회귀한 아들","author":"Kim","artist":"","seriesType":"MANHWA","seriesStatus":"MASS_RELEASED",
        "featuredImage":"https://storage.vortexscans.org/cover.webp",
        "genres":[{"id":1,"name":"Action"},{"id":2,"name":"Fantasy"}],
        "chapters":[
          {"id":101,"slug":"chapter-1","number":1,"createdAt":"2026-12-01T10:00:00.000Z"},
          {"id":102,"slug":"chapter-2","number":"2","title":"The Return","createdAt":"2026-12-08T10:00:00.000Z"},
          {"id":103,"slug":"chapter-2-5","number":2.5,"createdAt":"2026-12-10T10:00:00+08:00","isLocked":false,"price":0},
          {"id":104,"slug":"chapter-3","number":3,"createdAt":"2026-12-15T10:00:00.000Z","price":50,"chapterPurchased":false},
          {"id":105,"slug":"chapter-4","number":4,"createdAt":"2026-12-18T10:00:00.000Z","isTimeLocked":true}
        ]}}"#;

    const CHAPTER: &str = r#"{"chapter":{"images":[
        {"url":"https://storage.vortexscans.org/upload/series/x/2/02.webp","order":2},
        {"url":"https://storage.vortexscans.org/upload/series/x/2/01 a.webp","order":1},
        {"url":"https://storage.vortexscans.org/upload/series/x/2/03.webp"}
      ]}}"#;

    #[test]
    fn listing_hides_novels() {
        let novels = HashSet::from([15]);
        let page = parse_listing(LISTING, 1, &novels).unwrap();
        assert_eq!(page.items.len(), 1);
        let item = &page.items[0];
        assert_eq!(item.key, "/series/the-regressed-son");
        assert_eq!(item.title, "The Regressed Son");
        assert_eq!(
            item.cover_url.as_deref(),
            Some("https://storage.vortexscans.org/upload/series/the%20regressed%20son/cover.webp")
        );
        assert!(page.has_next, "40 series, 18 per page");
        assert!(parse_listing(LISTING, 2, &novels).unwrap().has_next);
        assert!(!parse_listing(LISTING, 3, &novels).unwrap().has_next);
    }

    #[test]
    fn details() {
        let d = parse_details(SERIES).unwrap();
        assert_eq!(d.key, "/series/the-regressed-son");
        assert_eq!(d.title, "The Regressed Son");
        assert_eq!(d.url.as_deref(), Some("https://vortexscans.org/series/the-regressed-son"));
        assert_eq!(
            d.description.as_deref(),
            Some("He went back in time.\nNow he fights.\n\nAlternative names: 회귀한 아들")
        );
        assert_eq!(d.authors, ["Kim"]);
        assert!(d.artists.is_empty());
        assert_eq!(d.genres, ["Manhwa", "Action", "Fantasy"]);
        assert_eq!(d.status, PublishStatus::Ongoing);
    }

    #[test]
    fn chapters_skip_locked_and_sort_newest_first() {
        let ch = parse_chapters(SERIES).unwrap();
        let keys: Vec<_> = ch.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "/series/the-regressed-son/chapter-2-5#103",
                "/series/the-regressed-son/chapter-2#102",
                "/series/the-regressed-son/chapter-1#101",
            ]
        );
        assert_eq!(ch[1].title.as_deref(), Some("Chapter 2 - The Return"));
        assert_eq!(ch[0].number, Some(2.5));
        assert_eq!(ch[1].number, Some(2.0));
        assert_eq!(ch[1].url.as_deref(), Some("https://vortexscans.org/series/the-regressed-son/chapter-2"));
        assert_eq!(ch[2].uploaded_at, Some(1_796_119_200), "2026-12-01T10:00:00Z");
        assert_eq!(ch[0].uploaded_at, Some(1_796_868_000), "2026-12-10T02:00:00Z");
    }

    #[test]
    fn pages_in_order() {
        let pages = parse_pages(CHAPTER).unwrap();
        let urls: Vec<_> = pages.iter().map(|p| p.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://storage.vortexscans.org/upload/series/x/2/01%20a.webp",
                "https://storage.vortexscans.org/upload/series/x/2/02.webp",
                "https://storage.vortexscans.org/upload/series/x/2/03.webp",
            ]
        );
        assert_eq!(pages[2].index, 2);
        assert_eq!(pages[0].headers, [("Referer".to_owned(), "https://vortexscans.org/".to_owned())]);
    }

    #[test]
    fn pages_from_chapter_html() {
        let html = r#"<html><body><header><img src="/logo.png"></header>
          <div class="comic-images-wrapper">
            <img data-reader-page-image="" src="https://storage.vortexscans.org/upload/series/w/1/01.webp" alt="1">
            <img data-reader-page-image="" src="data:image/gif;base64,R0" data-src="https://storage.vortexscans.org/upload/series/w/1/02 b.webp">
            <img src="https://storage.vortexscans.org/upload/series/w/1/03.webp">
            <img data-reader-page-image="" src="https://storage.vortexscans.org/upload/series/w/1/01.webp">
          </div></body></html>"#;
        let pages = parse_html_pages(html);
        let urls: Vec<_> = pages.iter().map(|p| p.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://storage.vortexscans.org/upload/series/w/1/01.webp",
                "https://storage.vortexscans.org/upload/series/w/1/02%20b.webp",
                "https://storage.vortexscans.org/upload/series/w/1/03.webp",
            ]
        );
        assert_eq!(pages[2].index, 2);
        assert!(parse_html_pages("<html><img src='/logo.png'></html>").is_empty());
    }

    #[test]
    fn locked_chapter_pages() {
        let err = parse_pages(r#"{"chapter":{"images":[],"isLockedByCoins":true}}"#).unwrap_err();
        assert!(err.to_string().contains("coins"));
    }

    #[test]
    fn keys() {
        assert_eq!(series_slug("/series/the-regressed-son"), Some("the-regressed-son"));
        assert_eq!(series_slug("https://vortexscans.org/series/abc/chapter-1#5"), Some("abc"));
        assert_eq!(series_slug("/comics/abc"), None);
        assert_eq!(chapter_id("/series/abc/chapter-1#5"), Some(5));
        assert_eq!(chapter_id("/series/abc/chapter-1"), None);
    }

    #[test]
    fn filters() {
        let f = build_filters(&[Genre { id: 7, name: "Action".into() }]);
        assert_eq!(f.len(), 5);
        assert!(matches!(&f[4], Filter::Multi { options, .. } if options[0].id == "7"));
        assert_eq!(build_filters(&[]).len(), 4);
    }

    #[test]
    fn iso_dates() {
        assert_eq!(parse_iso_date("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(parse_iso_date("1970-01-01T08:00:00+08:00"), Some(0));
        assert_eq!(parse_iso_date("2024-02-29"), Some(1_709_164_800));
        assert_eq!(parse_iso_date("yesterday"), None);
    }

    #[test]
    fn query_encoding() {
        assert_eq!(encode("solo leveling&co"), "solo%20leveling%26co");
    }
}
