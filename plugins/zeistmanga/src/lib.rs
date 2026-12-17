//! ZeistManga: one reader for every site built on the ZeistManga Blogger theme.
//!
//! This is a template plugin. The app installs a copy per site, and the site's address
//! and settings come from the host through [`noctra_plugin_sdk::site`]. The settings are
//! the ones Keiyoushi's ZeistManga extensions use (see `tools/keiyoushi_sites.py`):
//!
//! | Option | Meaning |
//! |---|---|
//! | `supports_latest` | `false` when the home page has no popular list: popular shows the newest series. |
//! | `chapter_category` | The Blogger label of chapter posts, `Chapter` by default. |
//! | `chapter_feed` | `new` or `old` for sites on those versions of the chapter list script. |
//! | `chapter_updated_date` | `true` to date chapters by their last edit. |
//! | `filters` | `true` when the site's labels support Keiyoushi's status, type, language and genre filters. |
//! | `*_selector` | A site's own CSS selector for one part of a page. |
//!
//! Lists come from Blogger's JSON feed. Series and chapter keys are post paths like
//! `/2024/05/solo-leveling.html`.

use noctra_plugin_sdk::prelude::*;
use noctra_template_kit::{Site, clean_text, encode, multi_filter, parse_date, parse_status, select_filter, texts};
use serde::Deserialize;

const EXAMPLE: &str = "https://example.com";
const PAGE_SIZE: u32 = 20;
const CHAPTER_PAGE: usize = 150;

const INCLUDED: &[&str] =
    &["Series", "Manga", "Manhwa", "Manhua", "Doujinshi", "Web Novel (JP)", "Web Novel (KR)", "Web Novel (CN)"];
const EXCLUDED: &[&str] = &["Anime", "Novel", "Novela"];

pub struct ZeistManga {
    site: Site,
}

impl Source for ZeistManga {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "zeistmanga".into(),
            name: "ZeistManga".into(),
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
        if !self.site.flag("supports_latest", true) {
            return self.latest(page);
        }
        if page > 1 {
            return Ok(MangaPage::default());
        }
        let body = self.get(&format!("{}/", self.site.base))?;
        Ok(MangaPage { items: parse_popular(&self.site, &body), has_next: false })
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        self.feed(page, &format!("&orderby=published&q={}", encode(&self.label_query("", &Filters::default()))))
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        self.filtered_search(query, page, &Filters::default())
    }

    fn filters(&self) -> Result<Vec<Filter>> {
        Ok(if self.site.flag("filters", false) { filter_list() } else { Vec::new() })
    }

    fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
        self.feed(page, &format!("&q={}", encode(&self.label_query(query, filters))))
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        parse_details(&self.site, &self.get(&self.site.url(key))?, key)
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        let body = self.get(&self.site.url(key))?;
        let title = Html::parse_document(&body).meta("og:title").unwrap_or_default();
        let feed = chapter_feed_url(&self.site, &body, &title);
        let category = self.site.option("chapter_category").unwrap_or("Chapter");
        let mut entries: Vec<Entry> = Vec::new();
        loop {
            let sep = if feed.contains('?') { '&' } else { '?' };
            let url = format!("{feed}{sep}start-index={}&max-results={CHAPTER_PAGE}", entries.len() + 1);
            let reply: Feed = self.json(&url)?;
            let Some(feed) = reply.feed else { break };
            let total: usize = feed.total.as_ref().and_then(|t| t.t.parse().ok()).unwrap_or(0);
            if feed.entry.is_empty() {
                break;
            }
            entries.extend(feed.entry);
            if entries.len() >= total || entries.len() > 20_000 {
                break;
            }
        }
        let prefer_updated = self.site.flag("chapter_updated_date", false);
        let now = noctra_plugin_sdk::now();
        Ok(entries
            .into_iter()
            .filter(|e| e.category.iter().any(|c| c.term == category))
            .filter_map(|e| e.to_chapter(&self.site, prefer_updated, now))
            .collect())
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

export_source!(ZeistManga);

impl ZeistManga {
    fn get(&self, url: &str) -> Result<String> {
        Ok(http::get(url).header("Referer", format!("{}/", self.site.base)).send()?.text().to_owned())
    }

    fn json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T> {
        http::get(url).header("Referer", format!("{}/", self.site.base)).header("Accept", "application/json").json()
    }

    /// One page of series from Blogger's feed; `params` adds the order and label query.
    fn feed(&self, page: u32, params: &str) -> Result<MangaPage> {
        let start = PAGE_SIZE * page.saturating_sub(1) + 1;
        let url = format!(
            "{}/feeds/posts/default/?alt=json&max-results={}&start-index={start}{params}",
            self.site.base,
            PAGE_SIZE + 1
        );
        let reply: Feed = self.json(&url)?;
        Ok(series_page(&self.site, reply))
    }

    fn label_query(&self, query: &str, filters: &Filters) -> String {
        label_query(self.site.option("chapter_category").unwrap_or("Chapter"), query, filters)
    }
}

/// Blogger's `q`: any series label, none of the excluded ones, then the search or filters.
pub fn label_query(chapter_category: &str, query: &str, filters: &Filters) -> String {
    let mut q = String::from("{");
    for label in INCLUDED {
        q.push_str(&format!("label:\"{label}\" "));
    }
    q.push('}');
    for label in EXCLUDED.iter().chain([&chapter_category]) {
        q.push_str(&format!("-label:\"{}\" ", label.trim()));
    }
    if !query.trim().is_empty() {
        q.push_str(query.trim());
    } else {
        for id in ["status", "type", "language"] {
            if let Some(value) = filters.get(id) {
                q.push_str(&format!("label:\"{}\" ", value.trim()));
            }
        }
        for genre in filters.included("genre") {
            q.push_str(&format!(" label:\"{}\"", genre.trim()));
        }
    }
    q.trim().to_owned()
}

pub fn filter_list() -> Vec<Filter> {
    let genres = [
        "Action",
        "Adventure",
        "Comedy",
        "Crime",
        "Drama",
        "Ecchi",
        "Fantasy",
        "Harem",
        "Historical",
        "Horror",
        "Isekai",
        "Josei",
        "Magic",
        "Martial Arts",
        "Medical",
        "Military",
        "Music",
        "Mystery",
        "One Shot",
        "Police",
        "Psychological",
        "Reincarnation",
        "Revenge",
        "Romance",
        "School Life",
        "Sci-Fi",
        "Seinen",
        "Shounen",
        "Slice of Life",
        "Sports",
        "Supernatural",
        "Survival",
        "Thriller",
        "Time Travel",
        "Tragedy",
        "Vampire",
    ];
    vec![
        select_filter(
            "status",
            "Status",
            &[
                ("", "All"),
                ("Ongoing", "Ongoing"),
                ("Completed", "Completed"),
                ("Dropped", "Dropped"),
                ("Upcoming", "Upcoming"),
                ("Hiatus", "Hiatus"),
                ("Cancelled", "Cancelled"),
            ],
            Some(""),
        ),
        select_filter(
            "type",
            "Type",
            &[("", "All"), ("Manga", "Manga"), ("Manhua", "Manhua"), ("Manhwa", "Manhwa"), ("Doujinshi", "Doujinshi")],
            Some(""),
        ),
        select_filter(
            "language",
            "Language",
            &[("", "All"), ("English", "English"), ("Indonesian", "Indonesian")],
            Some(""),
        ),
        multi_filter("genre", "Genres", genres.iter().map(|g| FilterOption::new(*g, *g)).collect(), false),
    ]
}

// ---- Blogger feed ------------------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct Feed {
    #[serde(default)]
    pub feed: Option<FeedBody>,
}

#[derive(Deserialize, Default)]
pub struct FeedBody {
    #[serde(rename = "openSearch$totalResults", default)]
    total: Option<Text>,
    #[serde(default)]
    entry: Vec<Entry>,
}

#[derive(Deserialize, Default)]
struct Text {
    #[serde(rename = "$t", default)]
    t: String,
}

#[derive(Deserialize, Default)]
struct Term {
    #[serde(default)]
    term: String,
}

#[derive(Deserialize, Default)]
struct Link {
    #[serde(default)]
    rel: String,
    #[serde(default)]
    href: String,
}

#[derive(Deserialize, Default)]
struct Thumb {
    #[serde(default)]
    url: String,
}

#[derive(Deserialize, Default)]
pub struct Entry {
    #[serde(default)]
    title: Option<Text>,
    #[serde(default)]
    published: Option<Text>,
    #[serde(default)]
    updated: Option<Text>,
    #[serde(default)]
    category: Vec<Term>,
    #[serde(default)]
    link: Vec<Link>,
    #[serde(default)]
    content: Option<Text>,
    #[serde(rename = "media$thumbnail", default)]
    thumbnail: Option<Thumb>,
}

impl Entry {
    fn href(&self) -> Option<&str> {
        self.link.iter().find(|l| l.rel == "alternate").map(|l| l.href.as_str()).filter(|h| !h.is_empty())
    }

    fn title(&self) -> Option<String> {
        self.title.as_ref().map(|t| noctra_plugin_sdk::text::collapse_whitespace(&t.t)).filter(|t| !t.is_empty())
    }

    fn cover(&self) -> Option<String> {
        if let Some(thumb) = self.thumbnail.as_ref().filter(|t| !t.url.is_empty()) {
            return Some(full_size(&thumb.url));
        }
        let html = Html::parse_fragment(&self.content.as_ref()?.t);
        html.select_first("img").ok().flatten()?.attr("src").map(str::to_owned)
    }

    fn to_chapter(&self, site: &Site, prefer_updated: bool, now: i64) -> Option<ChapterEntry> {
        let key = site.key(self.href()?);
        let title = self.title();
        let (first, second) = match prefer_updated {
            true => (&self.updated, &self.published),
            false => (&self.published, &self.updated),
        };
        let date = first.as_ref().or(second.as_ref()).and_then(|d| parse_date(&d.t, now));
        let number = title.as_deref().and_then(parse_chapter_number);
        Some(ChapterEntry { url: Some(site.url(&key)), key, title, number, uploaded_at: date })
    }
}

/// Blogger thumbnails come cropped and small (`/s72-c/`, `=s72-c`): ask for 600px wide.
pub fn full_size(url: &str) -> String {
    let mut out = url.to_owned();
    if let Some(start) = out.find("/s")
        && let Some(len) = out[start + 2..].find("-c/")
        && out[start + 2..start + 2 + len].chars().all(|c| c.is_ascii_digit())
    {
        out.replace_range(start..start + 2 + len + 3, "/w600/");
    }
    if let Some(start) = out.rfind("=s")
        && out.ends_with("-c")
        && out[start + 2..out.len() - 2].chars().all(|c| c.is_ascii_digit())
    {
        out.replace_range(start.., "=w600");
    }
    out
}

/// Series from a feed reply. The feed is asked for one extra entry to tell whether
/// there is a next page.
pub fn series_page(site: &Site, reply: Feed) -> MangaPage {
    let entries = reply.feed.map(|f| f.entry).unwrap_or_default();
    let has_next = entries.len() > PAGE_SIZE as usize;
    let mut items: Vec<MangaEntry> = Vec::new();
    for e in entries.iter().take(PAGE_SIZE as usize) {
        let (Some(href), Some(title)) = (e.href(), e.title()) else { continue };
        let key = site.key(href);
        if !items.iter().any(|i| i.key == key) {
            items.push(MangaEntry { key, title, cover_url: e.cover() });
        }
    }
    MangaPage { items, has_next }
}

// ---- pages of the site -------------------------------------------------------------

pub fn parse_popular(site: &Site, body: &str) -> Vec<MangaEntry> {
    let doc = Html::parse_document(body);
    let cards = site.selector("popular_selector", "div.PopularPosts div.grid > figure");
    let title_css = site.selector("popular_title_selector", "figcaption > a");
    let url_css = site.selector("popular_url_selector", "figcaption > a");
    let mut items: Vec<MangaEntry> = Vec::new();
    for card in doc.select_all(&cards).unwrap_or_default() {
        let title = card.select_first(&title_css).ok().flatten().and_then(clean_text);
        let href = card.select_first(&url_css).ok().flatten().and_then(|a| a.attr("href"));
        let (Some(title), Some(href)) = (title, href) else { continue };
        let key = site.key(href);
        if items.iter().any(|i| i.key == key) {
            continue;
        }
        let cover = card.select_first("img").ok().flatten().and_then(|i| i.attr("src")).map(|s| site.url(s));
        items.push(MangaEntry { key, title, cover_url: cover });
    }
    items
}

pub fn parse_details(site: &Site, body: &str, key: &str) -> Result<MangaDetails> {
    let doc = Html::parse_document(body);
    let scope_css = site.selector("details_selector", ".grid.gtc-235fr");
    let scope = doc.select_first(&scope_css)?.unwrap_or_else(|| doc.root_element());
    let title = doc
        .select_first("h1")?
        .and_then(clean_text)
        .or_else(|| doc.meta("og:title"))
        .ok_or_else(|| PluginError::parse("series title not found"))?;
    let cover = scope
        .select_first(&site.selector("thumbnail_selector", "img"))?
        .and_then(|i| i.attr("src"))
        .map(|s| site.url(s))
        .or_else(|| doc.meta("og:image"));
    let description = scope
        .select_first(&site.selector("description_selector", "#synopsis"))?
        .and_then(clean_text)
        .or_else(|| doc.meta("og:description"));
    let genres = texts(scope, &site.selector("genre_selector", "div.mt-15 > a[rel=tag]"));
    let mut authors = texts(scope, &site.selector("author_selector", "span#author"));
    let mut artists = texts(scope, &site.selector("artist_selector", "span#artist"));
    let mut status = scope
        .select_first(&site.selector("status_selector", "span[data-status]"))?
        .map(|e| parse_status(&e.text_trimmed()))
        .unwrap_or_default();
    // Rows of "label: value" in the info block.
    let info_css = site.selector("info_selector", ".y6x11p");
    let info_title = site.selector("info_title_selector", "strong");
    let info_value = site.selector("info_value_selector", "span.dt");
    for row in scope.select_all(&info_css)? {
        let own: String = row.children().filter_map(|c| c.value().as_text().map(|t| t.to_string())).collect();
        let label = match own.trim() {
            "" => row.select_first(&info_title)?.map(|e| e.text_trimmed()).unwrap_or_default(),
            l => l.to_owned(),
        };
        let Some(value) = row.select_first(&info_value)?.and_then(clean_text) else { continue };
        let has = |words: &[&str]| words.iter().any(|w| label.contains(w));
        if status == PublishStatus::Unknown && has(&["Status", "Estado", "الحالة"]) {
            status = parse_status(&value);
        } else if authors.is_empty() && has(&["Author", "Autor", "Mangaka", "الكاتب", "Yazar"]) {
            authors.push(value);
        } else if artists.is_empty() && has(&["Artist", "Artista", "الرسام", "Çizer"]) {
            artists.push(value);
        }
    }
    Ok(MangaDetails {
        key: key.to_owned(),
        title,
        cover_url: cover,
        url: Some(site.url(key)),
        description,
        authors,
        artists,
        genres,
        status,
    })
}

/// The text between the quotes after `marker` in `text`: `clwd.run('Solo')` gives `Solo`.
fn quoted_after(text: &str, marker: &str) -> Option<String> {
    let rest = &text[text.find(marker)? + marker.len()..];
    let rest = rest.trim_start();
    let quote = rest.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let rest = &rest[1..];
    Some(rest[..rest.find(quote)?].to_owned())
}

/// Percent-encodes a label for a feed path segment.
fn path_segment(label: &str) -> String {
    encode(label).replace('+', "%20")
}

/// Where a series' chapter list is: the label its page script loads, as a feed URL.
/// Falls back to the series title, which is the label on most sites.
pub fn chapter_feed_url(site: &Site, body: &str, title: &str) -> String {
    let doc = Html::parse_document(body);
    let api = format!("{}/feeds/posts/default/-", site.base);
    let category = site.option("chapter_category").unwrap_or("Chapter");
    let script = |css: &str| doc.select_first(css).ok().flatten().map(|s| s.inner_html());
    let new_feed = |label: String| format!("{api}/{}?alt=json", path_segment(&label));
    let old_feed = || -> Option<String> {
        let src = doc.select_first("#myUL > script").ok().flatten()?.attr("src")?;
        let path = src.split('?').next()?;
        Some(format!("{}{}?alt=json", site.base, path))
    };
    let clwd = script("#clwd > script").and_then(|s| quoted_after(&s, "clwd.run("));
    match site.option("chapter_feed") {
        Some("new") => {
            if let Some(label) = clwd.or_else(|| {
                script("#latest > script")
                    .and_then(|s| quoted_after(&s, "label =").or_else(|| quoted_after(&s, "label=")))
            }) {
                return new_feed(label);
            }
        }
        Some("old") => {
            if let Some(url) = old_feed() {
                return url;
            }
        }
        _ => {
            if let Some(feed) = clwd {
                return format!("{api}/{}/{}?alt=json", path_segment(category), path_segment(&feed));
            }
            if doc.select_first("#clwd > script").ok().flatten().is_none()
                && let Some(url) = old_feed()
            {
                return url;
            }
        }
    }
    format!("{api}/{}/{}?alt=json", path_segment(category), path_segment(title))
}

pub fn parse_pages(site: &Site, body: &str) -> Vec<String> {
    let doc = Html::parse_document(body);
    let css = site.selector("page_selector", "div.check-box div.separator");
    let mut urls: Vec<String> = Vec::new();
    for block in doc.select_all(&css).unwrap_or_default() {
        let imgs =
            if block.value().name() == "img" { vec![block] } else { block.select_all("img[src]").unwrap_or_default() };
        for img in imgs {
            if let Some(src) = img.attr("src").map(str::trim).filter(|s| !s.is_empty()) {
                let url = site.url(src);
                if !urls.contains(&url) {
                    urls.push(url);
                }
            }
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
    fn feed_entries() {
        let json = r#"{"feed":{"openSearch$totalResults":{"$t":"2"},"entry":[
            {"title":{"$t":"Solo Leveling"},"published":{"$t":"2024-05-02T10:00:00.000+07:00"},
             "category":[{"term":"Manhwa"}],"link":[{"rel":"replies","href":"x"},{"rel":"alternate","href":"https://example.com/2024/05/solo.html"}],
             "media$thumbnail":{"url":"https://blogger.googleusercontent.com/img/b/R29/s72-c/solo.jpg"}},
            {"title":{"$t":"Other"},"link":[{"rel":"alternate","href":"https://example.com/2024/05/other.html"}],
             "content":{"$t":"<p><img src=\"https://example.com/o.jpg\"></p>"}}]}}"#;
        let page = series_page(&site(), serde_json::from_str(json).unwrap());
        assert!(!page.has_next);
        assert_eq!(page.items[0].key, "/2024/05/solo.html");
        assert_eq!(
            page.items[0].cover_url.as_deref(),
            Some("https://blogger.googleusercontent.com/img/b/R29/w600/solo.jpg")
        );
        assert_eq!(page.items[1].cover_url.as_deref(), Some("https://example.com/o.jpg"));
        assert_eq!(full_size("https://x/abc=s72-c"), "https://x/abc=w600");
    }

    #[test]
    fn label_queries() {
        let q = label_query("Chapter", "solo", &Filters::default());
        assert!(q.starts_with("{label:\"Series\" "));
        assert!(q.contains("-label:\"Chapter\""));
        assert!(q.ends_with("solo"));
        let f = Filters::default().with("status", &["Ongoing"]).with("genre", &["Action", "Drama"]);
        assert!(label_query("Chapter", "", &f).ends_with("label:\"Ongoing\"  label:\"Action\" label:\"Drama\""));
    }

    #[test]
    fn chapter_feeds() {
        let body = r#"<div id="clwd"><script>clwd.run('Solo Leveling');</script></div>"#;
        assert_eq!(
            chapter_feed_url(&site(), body, "x"),
            "https://example.com/feeds/posts/default/-/Chapter/Solo%20Leveling?alt=json"
        );
        let old =
            r#"<div id="myUL"><script src="/feeds/posts/default/-/Solo?alt=json-in-script&callback=x"></script></div>"#;
        assert_eq!(chapter_feed_url(&site(), old, "x"), "https://example.com/feeds/posts/default/-/Solo?alt=json");
        assert_eq!(
            chapter_feed_url(&site(), "<p></p>", "Solo"),
            "https://example.com/feeds/posts/default/-/Chapter/Solo?alt=json"
        );
    }

    #[test]
    fn details_and_pages() {
        let html = r#"<h1>Solo Leveling</h1><div class="grid gtc-235fr"><img src="https://example.com/c.jpg">
            <div id="synopsis">A hunter.</div><div class="mt-15"><a rel="tag">Action</a><a rel="tag">Fantasy</a></div>
            <span data-status="1">Ongoing</span>
            <div class="y6x11p">Author <span class="dt">Chugong</span></div></div>
            <div class="check-box"><div class="separator"><a><img src="https://example.com/1.jpg"></a></div>
            <div class="separator"><img src="https://example.com/2.jpg"></div></div>"#;
        let d = parse_details(&site(), html, "/2024/05/solo.html").unwrap();
        assert_eq!(d.title, "Solo Leveling");
        assert_eq!(d.genres, ["Action", "Fantasy"]);
        assert_eq!(d.status, PublishStatus::Ongoing);
        assert_eq!(d.authors, ["Chugong"]);
        assert_eq!(parse_pages(&site(), html), ["https://example.com/1.jpg", "https://example.com/2.jpg"]);
    }
}
