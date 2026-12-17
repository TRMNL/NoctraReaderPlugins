//! Madara: one reader for every site built on the Madara WordPress theme (WP Manga),
//! the most common theme on manga sites.
//!
//! This is a template plugin. The app installs a copy per site, and the site's address
//! and settings come from the host through [`noctra_plugin_sdk::site`]. The settings are
//! the ones Keiyoushi's Madara extensions use (see `tools/keiyoushi_sites.py`):
//!
//! | Option | Meaning |
//! |---|---|
//! | `list` | `ajax` (default): series lists come from `admin-ajax.php`. `html`: from archive pages. |
//! | `chapter_mode` | Where the chapter list is: `MangaPage`, `MangaAjax`, `MangaAjaxPaginated`, `AdminAjax`, `AdminAjaxGetChapters` or `MangaAjaxQuery`. Others are tried when it finds nothing. |
//! | `manga_path` | The series directory, `manga` by default. |
//! | `manga_only` | `false` to also list novels and other non-manga posts. |
//! | `ajax_template` | The theme template the list request asks for. |
//! | `genre_path` | The genre directory, `manga-genre` by default. |
//! | `*_selector` | A site's own CSS selector for one part of a page. |
//!
//! Search filters follow Keiyoushi's: with ajax lists, sort, status, genres (any or all),
//! adult content, author, artist and year; with html lists, sort and one genre. The
//! genres come from the site's series directory.
//!
//! Series and chapter keys are paths on the site, like `/manga/solo-leveling/`.

use noctra_plugin_sdk::prelude::*;
use noctra_template_kit::{
    Site, clean_text, collect_options, form, image_url, last_segment, multi_filter, own_text, parse_date, parse_status,
    select_filter, texts,
};
use serde::Deserialize;

const PAGE_SIZE: usize = 25;
const EXAMPLE: &str = "https://example.com";

pub struct Madara {
    site: Site,
}

impl Source for Madara {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "madara".into(),
            name: "Madara".into(),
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
        match self.html_lists() {
            true => self.archive_page(page, "views"),
            false => self.ajax_list(page, Order::Views),
        }
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        match self.html_lists() {
            true => self.archive_page(page, "latest"),
            false => self.ajax_list(page, Order::Latest),
        }
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        self.filtered_search(query, page, &Filters::default())
    }

    fn filters(&self) -> Result<Vec<Filter>> {
        // No genres when the directory doesn't load; the other filters still work.
        let genres = self
            .get(&format!("{}/{}/", self.site.base, self.manga_path()))
            .map(|body| parse_genres(&self.site, &body))
            .unwrap_or_default();
        Ok(filter_list(self.html_lists(), genres))
    }

    fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
        if self.html_lists() {
            let sort = filters.get("sort").unwrap_or_default();
            if let Some(genre) = filters.get("genre") {
                let path = format!("{}/{}/", self.genre_path(), genre.trim_matches('/'));
                return self.archive_at(&path, page, sort, query);
            }
            return match query.trim().is_empty() {
                true => self.archive_page(page, if sort.is_empty() { "views" } else { sort }),
                false => self.html_search(query, page),
            };
        }
        if query.trim().is_empty() && filters.is_empty() {
            return self.popular(page);
        }
        self.ajax_query(page, query, ajax_filter_fields(filters, self.site.flag("manga_only", true)))
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        let body = self.get(&self.site.url(key))?;
        parse_details(&self.site, &body, key)
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        let series_url = self.site.url(key);
        let body = self.get(&series_url)?;
        let now = noctra_plugin_sdk::now();
        let configured = self.site.option("chapter_mode").unwrap_or("MangaPage");
        // The configured way first, then the others: sites switch theme versions.
        let mut modes = vec![configured];
        modes.extend(
            ["MangaPage", "MangaAjax", "AdminAjax", "AdminAjaxGetChapters"].into_iter().filter(|m| *m != configured),
        );
        let mut last_error = None;
        for mode in modes {
            match self.chapters_by(mode, key, &body, now) {
                Ok(chapters) if !chapters.is_empty() => return Ok(chapters),
                Ok(_) => {}
                Err(e) => last_error = Some(e),
            }
        }
        match last_error {
            Some(e @ PluginError::Challenge { .. }) => Err(e),
            _ => Ok(Vec::new()),
        }
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        let url = self.site.url(chapter_key);
        let mut body = self.get(&url)?;
        // Paged readers show one image per page; the list style shows them all.
        if Html::parse_document(&body).select_first("#single-pager")?.is_some() {
            let sep = if url.contains('?') { '&' } else { '?' };
            body = self.get(&format!("{url}{sep}style=list"))?;
        }
        parse_pages(&self.site, &body, &url)
    }
}

export_source!(Madara);

#[derive(Clone, Copy)]
enum Order {
    Views,
    Latest,
}

impl Madara {
    fn html_lists(&self) -> bool {
        self.site.option("list") == Some("html")
    }

    fn manga_path(&self) -> String {
        self.site.option("manga_path").unwrap_or("manga").trim_matches('/').to_owned()
    }

    fn get(&self, url: &str) -> Result<String> {
        Ok(http::get(url).header("Referer", format!("{}/", self.site.base)).send()?.text().to_owned())
    }

    fn post(&self, url: &str, body: String, referer: &str) -> Result<noctra_plugin_sdk::http::Response> {
        http::post(url, body)
            .header("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8")
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Referer", referer.to_owned())
            .send()
    }

    fn genre_path(&self) -> String {
        self.site.option("genre_path").unwrap_or("manga-genre").trim_matches('/').to_owned()
    }

    fn ajax_list(&self, page: u32, order: Order) -> Result<MangaPage> {
        let sort_key = match order {
            Order::Views => "_wp_manga_views",
            Order::Latest => "_latest_update",
        };
        self.ajax_query(page, "", sort_fields(sort_key))
    }

    /// One page of `madara_load_more`, with `extra` fields for sorting and filtering.
    fn ajax_query(&self, page: u32, query: &str, extra: Vec<(String, String)>) -> Result<MangaPage> {
        let template = self.site.option("ajax_template").unwrap_or("madara-core/content/content-archive");
        let page_index = page.saturating_sub(1).to_string();
        let page_size = PAGE_SIZE.to_string();
        let mut fields: Vec<(&str, &str)> = vec![
            ("action", "madara_load_more"),
            ("page", &page_index),
            ("template", template),
            ("vars[paged]", "1"),
            ("vars[template]", "archive"),
            ("vars[posts_per_page]", &page_size),
            ("vars[post_type]", "wp-manga"),
            ("vars[post_status]", "publish"),
            ("vars[manga_archives_item_layout]", "big_thumbnail"),
        ];
        if self.site.flag("manga_only", true) {
            fields.push(("vars[meta_query][0][key]", "_wp_manga_chapter_type"));
            fields.push(("vars[meta_query][0][value]", "manga"));
        }
        if !query.trim().is_empty() {
            fields.push(("vars[s]", query.trim()));
        }
        fields.extend(extra.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        let url = format!("{}/wp-admin/admin-ajax.php", self.site.base);
        let res = self.post(&url, form(&fields), &format!("{}/", self.site.base))?;
        let items = parse_archive(&self.site, res.text())?;
        let has_next = items.len() >= PAGE_SIZE;
        Ok(MangaPage { items, has_next })
    }

    fn archive_page(&self, page: u32, order: &str) -> Result<MangaPage> {
        self.archive_at(&format!("{}/", self.manga_path()), page, order, "")
    }

    /// A listing page under `path` (the series or a genre directory), sorted and searched.
    fn archive_at(&self, path: &str, page: u32, order: &str, query: &str) -> Result<MangaPage> {
        let mut url = format!("{}/{}", self.site.base, path.trim_start_matches('/'));
        if page > 1 {
            url.push_str(&format!("page/{page}/"));
        }
        let mut params = Vec::new();
        if !order.is_empty() {
            params.push(format!("m_orderby={}", noctra_template_kit::encode(order)));
        }
        if !query.trim().is_empty() {
            params.push(format!("s={}", noctra_template_kit::encode(query.trim())));
        }
        if !params.is_empty() {
            url.push('?');
            url.push_str(&params.join("&"));
        }
        let body = self.get(&url)?;
        let items = parse_archive(&self.site, &body)?;
        let has_next = has_next_page(&self.site, &body)?;
        Ok(MangaPage { items, has_next })
    }

    fn html_search(&self, query: &str, page: u32) -> Result<MangaPage> {
        let mut url = format!("{}/", self.site.base);
        if page > 1 {
            url.push_str(&format!("page/{page}/"));
        }
        url.push_str(&format!("?s={}&post_type=wp-manga", noctra_template_kit::encode(query.trim())));
        let body = self.get(&url)?;
        let mut items = parse_archive(&self.site, &body)?;
        if items.is_empty() {
            items = parse_search_cards(&self.site, &body)?;
        }
        let has_next = has_next_page(&self.site, &body)?;
        Ok(MangaPage { items, has_next })
    }

    fn chapters_by(&self, mode: &str, key: &str, series: &str, now: i64) -> Result<Vec<ChapterEntry>> {
        let series_url = self.site.url(key);
        let path = key.trim_end_matches('/');
        let ajax = format!("{}/wp-admin/admin-ajax.php", self.site.base);
        match mode {
            "MangaAjax" => {
                let res = self.post(&format!("{}{path}/ajax/chapters/", self.site.base), String::new(), &series_url)?;
                parse_chapters(&self.site, res.text(), now)
            }
            "MangaAjaxPaginated" => {
                let mut all: Vec<ChapterEntry> = Vec::new();
                for page in 1..=100 {
                    let url = format!("{}{path}/ajax/chapters/?t={page}", self.site.base);
                    let chapters = match self.post(&url, String::new(), &series_url) {
                        Ok(res) => parse_chapters(&self.site, res.text(), now)?,
                        Err(PluginError::Http { status: Some(404), .. }) => break,
                        Err(e) => return Err(e),
                    };
                    let repeats = chapters.last().is_some_and(|c| all.last().is_some_and(|l| l.key == c.key));
                    if chapters.is_empty() || repeats {
                        break;
                    }
                    all.extend(chapters);
                }
                Ok(all)
            }
            "AdminAjax" => {
                let Some(id) = post_id(series) else { return Ok(Vec::new()) };
                let res = self.post(&ajax, form(&[("action", "manga_get_chapters"), ("manga", &id)]), &series_url)?;
                parse_chapters(&self.site, res.text(), now)
            }
            "AdminAjaxGetChapters" => {
                let Some(id) = post_id(series) else { return Ok(Vec::new()) };
                let body = form(&[("action", "wp-manga-get-chapters"), ("manga_id", &id), ("offset", "0")]);
                let res = self.post(&ajax, body, &series_url)?;
                let reply: GetChapters = res.json()?;
                match reply.data.html {
                    Some(html) => parse_chapters(&self.site, &html, now),
                    None => Err(PluginError::other(reply.data.message.unwrap_or_else(|| "no chapters".into()))),
                }
            }
            "MangaAjaxQuery" => {
                let slug = path.rsplit('/').next().unwrap_or_default();
                let body = form(&[("manga-core", slug), ("manga_ajax", "1"), ("maction", "get_chapters")]);
                let res = self.post(&format!("{}/index.php", self.site.base), body, &series_url)?;
                parse_chapters(&self.site, res.text(), now)
            }
            _ => parse_chapters(&self.site, series, now),
        }
    }
}

#[derive(Deserialize)]
struct GetChapters {
    data: GetChaptersData,
}

#[derive(Deserialize)]
struct GetChaptersData {
    html: Option<String>,
    message: Option<String>,
}

// ---- filters ----------------------------------------------------------------------

const SORTS: &[(&str, &str)] = &[
    ("", "Relevance"),
    ("latest", "Latest"),
    ("alphabet", "A-Z"),
    ("rating", "Rating"),
    ("trending", "Trending"),
    ("views", "Most views"),
    ("new-manga", "New"),
];

const STATUSES: &[(&str, &str)] = &[
    ("on-going", "Ongoing"),
    ("end", "Completed"),
    ("on-hold", "On hold"),
    ("canceled", "Cancelled"),
    ("upcoming", "Upcoming"),
];

/// The filters a Madara site offers; `html` sites only take a sort order and one genre.
pub fn filter_list(html: bool, genres: Vec<FilterOption>) -> Vec<Filter> {
    if html {
        let mut out = vec![select_filter("sort", "Sort by", &SORTS[1..], Some("views"))];
        if !genres.is_empty() {
            let mut options = vec![FilterOption::new("", "All")];
            options.extend(genres);
            out.push(Filter::Select {
                id: "genre".into(),
                name: "Genre".into(),
                options,
                default: Some(String::new()),
            });
        }
        return out;
    }
    let mut out = vec![
        select_filter("sort", "Sort by", SORTS, Some("")),
        multi_filter("status", "Status", noctra_template_kit::options(STATUSES), false),
    ];
    if !genres.is_empty() {
        out.push(multi_filter("genre", "Genres", genres, false));
        out.push(select_filter("genre_match", "Genres match", &[("", "Any"), ("all", "All")], Some("")));
    }
    out.push(select_filter("adult", "Adult content", &[("", "All"), ("none", "None"), ("only", "Only")], Some("")));
    out.extend([
        Filter::Text { id: "author".into(), name: "Author".into() },
        Filter::Text { id: "artist".into(), name: "Artist".into() },
        Filter::Text { id: "year".into(), name: "Year".into() },
    ]);
    out
}

/// Genre slugs from the genre links of a series directory page.
pub fn parse_genres(site: &Site, body: &str) -> Vec<FilterOption> {
    let doc = Html::parse_document(body);
    let dir = site.option("genre_path").unwrap_or("manga-genre").trim_matches('/').to_owned();
    let css = format!("div.genres a[href*='/{dir}/'], .genres_wrap a[href*='/{dir}/'], .menu-item a[href*='/{dir}/']");
    collect_options(doc.root_element(), &css, |a| {
        let href = a.attr("href")?;
        let (_, rest) = href.split_once(&format!("/{dir}/"))?;
        last_segment(rest)
    })
    .into_iter()
    .map(|mut o| {
        // Genre links often end in a count: "Action (120)".
        if let Some((name, count)) = o.name.rsplit_once(" (")
            && count.trim_end_matches(')').chars().all(|c| c.is_ascii_digit() || c == ',')
        {
            o.name = name.trim().to_owned();
        }
        o
    })
    .collect()
}

fn sort_fields(meta_key: &str) -> Vec<(String, String)> {
    vec![
        ("vars[orderby]".into(), "meta_value_num".into()),
        ("vars[meta_key]".into(), meta_key.into()),
        ("vars[order]".into(), "DESC".into()),
    ]
}

/// The `madara_load_more` fields for a filtered search, as Keiyoushi's Madara sends them.
pub fn ajax_filter_fields(filters: &Filters, manga_only: bool) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut push = |k: String, v: &str| out.push((k, v.to_owned()));
    let mut meta = usize::from(manga_only);
    let mut tax = 0;
    for (id, taxonomy) in [("author", "wp-manga-author"), ("artist", "wp-manga-artist"), ("year", "wp-manga-release")] {
        if let Some(value) = filters.get(id) {
            push(format!("vars[tax_query][{tax}][taxonomy]"), taxonomy);
            push(format!("vars[tax_query][{tax}][field]"), "name");
            push(format!("vars[tax_query][{tax}][terms]"), value.trim());
            tax += 1;
        }
    }
    let statuses = filters.included("status");
    if !statuses.is_empty() {
        push(format!("vars[meta_query][{meta}][key]"), "_wp_manga_status");
        push(format!("vars[meta_query][{meta}][compare]"), "IN");
        for (i, status) in statuses.iter().enumerate() {
            push(format!("vars[meta_query][{meta}][value][{i}]"), status);
        }
        meta += 1;
    }
    match filters.get("adult") {
        Some("none") => {
            push(format!("vars[meta_query][{meta}][key]"), "manga_adult_content");
            push(format!("vars[meta_query][{meta}][compare]"), "not exists");
        }
        Some("only") => {
            push(format!("vars[meta_query][{meta}][key]"), "manga_adult_content");
            push(format!("vars[meta_query][{meta}][compare]"), "exists");
        }
        _ => {}
    }
    let genres = filters.included("genre");
    if !genres.is_empty() {
        push(format!("vars[tax_query][{tax}][taxonomy]"), "wp-manga-genre");
        push(format!("vars[tax_query][{tax}][field]"), "slug");
        for (i, genre) in genres.iter().enumerate() {
            push(format!("vars[tax_query][{tax}][terms][{i}]"), genre);
        }
        if filters.get("genre_match") == Some("all") {
            push(format!("vars[tax_query][{tax}][operator]"), "AND");
        }
    }
    match filters.get("sort").unwrap_or_default() {
        "latest" => out.extend(sort_fields("_latest_update")),
        "trending" => out.extend(sort_fields("_wp_manga_week_views_value")),
        "views" => out.extend(sort_fields("_wp_manga_views")),
        "alphabet" => out.extend([("vars[orderby]".into(), "post_title".into()), ("vars[order]".into(), "ASC".into())]),
        "new-manga" => out.extend([("vars[orderby]".into(), "date".into()), ("vars[order]".into(), "DESC".into())]),
        "rating" => out.extend(
            [
                ("vars[meta_query][query_average_reviews][key]", "_manga_avarage_reviews"),
                ("vars[meta_query][query_average_reviews][compare]", "EXISTS"),
                ("vars[meta_query][query_total_reviews][key]", "_manga_total_votes"),
                ("vars[meta_query][query_total_reviews][compare]", "EXISTS"),
                ("vars[orderby][query_average_reviews]", "DESC"),
                ("vars[orderby][query_total_reviews]", "DESC"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned())),
        ),
        _ => {}
    }
    out
}

// ---- parsing (plain functions of the page, tested below) -------------------------

pub fn parse_archive(site: &Site, body: &str) -> Result<Vec<MangaEntry>> {
    let doc = Html::parse_document(body);
    let cards = site.selector("archive_selector", "div.page-item-detail, .manga__item, .c-tabs-item__content");
    let link_css = site.selector("archive_link_selector", ".post-title a");
    let mut items: Vec<MangaEntry> = Vec::new();
    for card in doc.select_all(&cards)? {
        let Some(link) = card.select_first(&link_css)? else { continue };
        let Some(href) = link.attr("href").map(str::trim).filter(|h| !h.is_empty() && !h.starts_with('#')) else {
            continue;
        };
        let key = site.key(href);
        let title = link.text_trimmed();
        if title.is_empty() || items.iter().any(|i| i.key == key) {
            continue;
        }
        let cover = card.select_first("img")?.and_then(|img| image_url(site, img));
        items.push(MangaEntry { key, title, cover_url: cover });
    }
    Ok(items)
}

pub fn parse_search_cards(site: &Site, body: &str) -> Result<Vec<MangaEntry>> {
    let doc = Html::parse_document(body);
    let cards = site.selector("search_selector", ".c-tabs-item__content");
    let mut items: Vec<MangaEntry> = Vec::new();
    for card in doc.select_all(&cards)? {
        let Some(link) = card.select_first(".post-title a")? else { continue };
        let Some(href) = link.attr("href") else { continue };
        let key = site.key(href);
        if items.iter().any(|i| i.key == key) {
            continue;
        }
        let cover = card.select_first("img")?.and_then(|img| image_url(site, img));
        items.push(MangaEntry { key, title: link.text_trimmed(), cover_url: cover });
    }
    Ok(items)
}

fn has_next_page(site: &Site, body: &str) -> Result<bool> {
    let css = site.selector("next_page_selector", "div.nav-previous, a.nextpostslink, #navigation-ajax");
    Ok(Html::parse_document(body).select_first(&css)?.is_some())
}

pub fn parse_details(site: &Site, body: &str, key: &str) -> Result<MangaDetails> {
    let doc = Html::parse_document(body);
    let root = doc.root_element();
    let title = root
        .select_first(&site.selector("title_selector", "div.post-title h3, div.post-title h1, #manga-title > h1"))?
        .map(own_text)
        .filter(|t| !t.is_empty())
        .or_else(|| doc.meta("og:title"))
        .ok_or_else(|| PluginError::parse("series title not found"))?;
    let description = root
        .select_first(&site.selector(
            "description_selector",
            "div.description-summary div.summary__content, div.summary_content div.post-content_item > h5 + div, \
             div.summary_content div.manga-excerpt, div.manga-excerpt",
        ))?
        .and_then(description_text)
        .or_else(|| doc.meta("og:description"));
    let cover = root
        .select_first(&site.selector("thumbnail_selector", "div.summary_image img"))?
        .and_then(|img| image_url(site, img))
        .or_else(|| doc.meta("og:image"));
    let mut genres = texts(root, &site.selector("genre_selector", "div.genres-content a"));
    for tag in texts(root, "div.tags-content a") {
        if !genres.iter().any(|g| g.eq_ignore_ascii_case(&tag)) {
            genres.push(tag);
        }
    }
    Ok(MangaDetails {
        key: key.to_owned(),
        title,
        cover_url: cover,
        url: Some(site.url(key)),
        description,
        authors: texts(root, &site.selector("author_selector", "div.author-content > a, div.manga-authors > a")),
        artists: texts(root, &site.selector("artist_selector", "div.artist-content > a")),
        genres,
        status: status(site, root)?,
    })
}

/// Paragraphs of the synopsis, one per line.
fn description_text(el: ElementRef<'_>) -> Option<String> {
    let paragraphs: Vec<String> = el.select_all("p").unwrap_or_default().into_iter().filter_map(clean_text).collect();
    if paragraphs.is_empty() { clean_text(el) } else { Some(paragraphs.join("\n\n")) }
}

fn status(site: &Site, root: ElementRef<'_>) -> Result<PublishStatus> {
    // The site's own selector, then the "Status" row, then any summary value that reads as a status.
    if let Some(css) = site.option("status_selector").filter(|c| selector(c).is_ok()) {
        let found = root.select_all(css)?.into_iter().rev().map(|e| parse_status(&e.text_trimmed()));
        if let Some(s) = found.into_iter().find(|s| *s != PublishStatus::Unknown) {
            return Ok(s);
        }
    }
    let labels = ["status", "statut", "estado", "durum", "situação", "stato", "الحالة", "trạng thái", "状态", "статус"];
    if let Some(v) = noctra_template_kit::labelled(root, "div.post-content_item, div.post-status > div", &labels) {
        let s = parse_status(&v);
        if s != PublishStatus::Unknown {
            return Ok(s);
        }
    }
    Ok(root
        .select_all("div.summary-content")?
        .into_iter()
        .rev()
        .map(|e| parse_status(&e.text_trimmed()))
        .find(|s| *s != PublishStatus::Unknown)
        .unwrap_or_default())
}

/// The WordPress post id of a series page, which some chapter requests need.
pub fn post_id(body: &str) -> Option<String> {
    let doc = Html::parse_document(body);
    let attr = |css: &str, name: &str| {
        doc.select_first(css)
            .ok()
            .flatten()
            .and_then(|e| e.attr(name))
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    attr("[id^=manga-chapters-holder]", "data-id")
        .or_else(|| attr("input.rating-post-id", "value"))
        .or_else(|| attr("a[data-post]", "data-post"))
        .or_else(|| {
            attr("link[rel=shortlink]", "href")
                .and_then(|h| h.split_once("?p=").map(|(_, id)| id.split('&').next().unwrap_or(id).to_owned()))
        })
        .or_else(|| attr("#manga-reading-nav-head[data-id]", "data-id"))
}

pub fn parse_chapters(site: &Site, body: &str, now: i64) -> Result<Vec<ChapterEntry>> {
    let doc = Html::parse_document(body);
    let rows = site.selector("chapter_selector", "li.wp-manga-chapter");
    let link_css = site.selector("chapter_link_selector", "a");
    let name_css = site.option("chapter_name_selector").filter(|c| selector(c).is_ok());
    let date_css = site.selector("chapter_date_selector", "span.chapter-release-date");
    let mut out: Vec<ChapterEntry> = Vec::new();
    for row in doc.select_all(&rows)? {
        let Some(link) = row.select_first(&link_css)? else { continue };
        let Some(href) = link.attr("href").map(str::trim) else { continue };
        // Locked premium chapters link to "#" until bought.
        if href.is_empty() || href.starts_with('#') || href.starts_with("javascript:") {
            continue;
        }
        let key = site.key(href);
        if out.iter().any(|c| c.key == key) {
            continue;
        }
        let name = match name_css {
            Some(css) => row.select_first(css)?.map(|e| e.text_trimmed()),
            None => None,
        }
        .unwrap_or_else(|| own_text(link))
        .trim()
        .to_owned();
        // A "new" badge is an image whose alt is the date; otherwise the date text.
        let date = row
            .select_first("img:not(.thumb)")?
            .and_then(|i| i.attr("alt").map(str::to_owned))
            .filter(|a| !a.trim().is_empty())
            .or_else(|| row.select_first("span a").ok().flatten().and_then(|a| a.attr("title").map(str::to_owned)))
            .or_else(|| row.select_first(&date_css).ok().flatten().map(|e| e.text_trimmed()));
        let title = Some(name).filter(|n| !n.is_empty());
        let number = title.as_deref().and_then(parse_chapter_number).or_else(|| parse_chapter_number(&key));
        out.push(ChapterEntry {
            url: Some(site.url(&key)),
            key,
            title,
            number,
            uploaded_at: date.and_then(|d| parse_date(&d, now)),
        });
    }
    Ok(out)
}

pub fn parse_pages(site: &Site, body: &str, chapter_url: &str) -> Result<Vec<PageEntry>> {
    let doc = Html::parse_document(body);
    let css = site.selector("page_selector", "div.page-break, li.blocks-gallery-item, .reading-content .text-left");
    let mut urls: Vec<String> = Vec::new();
    for block in doc.select_all(&css)? {
        let img = if block.value().name() == "img" { Some(block) } else { block.select_first("img")? };
        if let Some(url) = img.and_then(|i| image_url(site, i))
            && !urls.contains(&url)
        {
            urls.push(url);
        }
    }
    if urls.is_empty() {
        if doc.select_first("#chapter-protector-data")?.is_some() {
            return Err(PluginError::other("This chapter is encrypted by the site. Open it in your browser."));
        }
        if doc.select_first(".content-blocked.login-required")?.is_some() {
            return Err(PluginError::other("The site needs you to sign in to read this chapter."));
        }
        return Err(PluginError::parse("no page images found"));
    }
    let referer = vec![("Referer".to_owned(), chapter_url.to_owned())];
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(i, url)| PageEntry { index: i as u32, url, headers: referer.clone() })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn site() -> Site {
        Site::new("https://example.com", BTreeMap::new())
    }

    #[test]
    fn archive() {
        let html = r#"
            <div class="page-item-detail manga">
              <div class="item-thumb"><a href="https://example.com/manga/solo-leveling/"><img data-src="https://example.com/c/solo-175x238.jpg" src="data:x"></a></div>
              <div class="item-summary"><div class="post-title font-title"><h3 class="h5"><a href="https://example.com/manga/solo-leveling/">Solo Leveling</a></h3></div></div>
            </div>
            <div class="page-item-detail manga"><div class="post-title"><h3><a href="https://example.com/manga/omniscient/">Omniscient Reader</a></h3></div>
              <img srcset="https://example.com/c/o-110x150.jpg 110w, https://example.com/c/o-175x238.jpg 175w"></div>
            <div class="page-item-detail manga"><div class="post-title"><h3><a href="https://example.com/manga/omniscient/">Duplicate</a></h3></div></div>"#;
        let items = parse_archive(&site(), html).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].key, "/manga/solo-leveling/");
        assert_eq!(items[0].title, "Solo Leveling");
        assert_eq!(items[0].cover_url.as_deref(), Some("https://example.com/c/solo-175x238.jpg"));
        assert_eq!(items[1].cover_url.as_deref(), Some("https://example.com/c/o-175x238.jpg"));
    }

    #[test]
    fn search_cards() {
        let html = r#"<div class="c-tabs-item__content"><div class="tab-thumb"><img src="/c/s.jpg"></div>
            <div class="tab-summary"><div class="post-title"><h3><a href="https://example.com/manga/solo/">Solo</a></h3></div></div></div>"#;
        // Search results use the archive layout's .c-tabs-item__content too.
        let items = parse_archive(&site(), html).unwrap();
        assert_eq!(items[0].key, "/manga/solo/");
        assert_eq!(
            parse_search_cards(&site(), html).unwrap()[0].cover_url.as_deref(),
            Some("https://example.com/c/s.jpg")
        );
    }

    #[test]
    fn details() {
        let html = r#"<head><meta property="og:image" content="https://example.com/og.jpg"></head>
            <div class="post-title"><h1><span class="manga-title-badges hot">HOT</span> Solo Leveling </h1></div>
            <div class="summary_image"><a><img data-src="https://example.com/c/solo.jpg"></a></div>
            <div class="post-content_item"><div class="summary-heading"><h5>Author(s)</h5></div>
              <div class="summary-content"><div class="author-content"><a>Chugong</a></div></div></div>
            <div class="post-content_item"><div class="summary-heading"><h5>Genre(s)</h5></div>
              <div class="summary-content"><div class="genres-content"><a>Action</a>, <a>Fantasy</a></div></div></div>
            <div class="post-status"><div class="post-content_item"><div class="summary-heading"><h5>Status</h5></div>
              <div class="summary-content"> Completed </div></div></div>
            <div class="description-summary"><div class="summary__content"><p>First.</p><p>Second.</p></div></div>"#;
        let d = parse_details(&site(), html, "/manga/solo-leveling/").unwrap();
        assert_eq!(d.title, "Solo Leveling");
        assert_eq!(d.authors, ["Chugong"]);
        assert_eq!(d.genres, ["Action", "Fantasy"]);
        assert_eq!(d.status, PublishStatus::Completed);
        assert_eq!(d.description.as_deref(), Some("First.\n\nSecond."));
        assert_eq!(d.cover_url.as_deref(), Some("https://example.com/c/solo.jpg"));
        assert_eq!(d.url.as_deref(), Some("https://example.com/manga/solo-leveling/"));
    }

    #[test]
    fn site_selectors_override_defaults() {
        let mut options = BTreeMap::new();
        options.insert("status_selector".into(), ".manga-status".into());
        options.insert("title_selector".into(), "div.manga-title > h2".into());
        let site = Site::new("https://example.com", options);
        let html = r#"<div class="manga-title"><h2>Custom</h2></div><span class="manga-status">مستمرة</span>"#;
        let d = parse_details(&site, html, "/serie/x/").unwrap();
        assert_eq!(d.title, "Custom");
        assert_eq!(d.status, PublishStatus::Ongoing);
    }

    #[test]
    fn chapters() {
        let html = r##"<ul class="main version-chap">
            <li class="wp-manga-chapter"><a href="https://example.com/manga/solo/chapter-201/"> Chapter 201 </a>
              <span class="chapter-release-date"><a title="2 days ago" class="c-new-tag"><img alt="2 days ago"></a></span></li>
            <li class="wp-manga-chapter"><a href="https://example.com/manga/solo/chapter-200-5/">Chapter 200.5 - Extra</a>
              <span class="chapter-release-date"><i>December 5, 2026</i></span></li>
            <li class="wp-manga-chapter premium-block"><a href="#">Chapter 202</a></li></ul>"##;
        let now = 2_000_000_000;
        let ch = parse_chapters(&site(), html, now).unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].key, "/manga/solo/chapter-201/");
        assert_eq!(ch[0].title.as_deref(), Some("Chapter 201"));
        assert_eq!(ch[0].number, Some(201.0));
        assert_eq!(ch[0].uploaded_at, Some(now - 2 * 86_400));
        assert_eq!(ch[1].number, Some(200.5));
        assert!(ch[1].uploaded_at.is_some());
    }

    #[test]
    fn filters() {
        let html = r#"<div class="genres"><ul>
            <li><a href="https://example.com/manga-genre/action/">Action <span class="count">(120)</span></a></li>
            <li><a href="https://example.com/manga-genre/slice-of-life/">Slice of Life</a></li>
            <li><a href="https://example.com/manga-genre/action/">Action again</a></li></ul></div>"#;
        let genres = parse_genres(&site(), html);
        assert_eq!(
            genres,
            [FilterOption::new("action", "Action"), FilterOption::new("slice-of-life", "Slice of Life")]
        );
        let ajax = filter_list(false, genres.clone());
        assert!(ajax.iter().any(|f| f.id() == "genre_match"));
        assert_eq!(filter_list(true, genres).len(), 2);
        assert_eq!(filter_list(false, Vec::new()).iter().filter(|f| f.id().starts_with("genre")).count(), 0);

        let chosen = Filters::default()
            .with("status", &["on-going", "end"])
            .with("genre", &["action"])
            .with("genre_match", &["all"])
            .with("author", &["Chugong"])
            .with("sort", &["latest"]);
        let fields = ajax_filter_fields(&chosen, true);
        let has = |k: &str, v: &str| fields.iter().any(|(a, b)| a == k && b == v);
        assert!(has("vars[tax_query][0][taxonomy]", "wp-manga-author"));
        assert!(has("vars[tax_query][0][terms]", "Chugong"));
        assert!(has("vars[meta_query][1][key]", "_wp_manga_status"));
        assert!(has("vars[meta_query][1][value][1]", "end"));
        assert!(has("vars[tax_query][1][terms][0]", "action"));
        assert!(has("vars[tax_query][1][operator]", "AND"));
        assert!(has("vars[meta_key]", "_latest_update"));
        assert!(ajax_filter_fields(&Filters::default(), true).is_empty());
    }

    #[test]
    fn post_ids() {
        assert_eq!(post_id(r#"<div id="manga-chapters-holder" data-id="4321"></div>"#).as_deref(), Some("4321"));
        assert_eq!(post_id(r#"<link rel="shortlink" href="https://example.com/?p=77">"#).as_deref(), Some("77"));
        assert_eq!(post_id("<p>none</p>"), None);
    }

    #[test]
    fn pages() {
        let html = r#"<div class="reading-content">
            <div class="page-break no-gaps"><img id="image-0" data-src=" https://cdn.example.com/1.jpg " class="wp-manga-chapter-img"></div>
            <div class="page-break no-gaps"><img id="image-1" src="https://cdn.example.com/2.jpg"></div></div>"#;
        let url = "https://example.com/manga/solo/chapter-1/";
        let p = parse_pages(&site(), html, url).unwrap();
        assert_eq!(
            p.iter().map(|p| p.url.as_str()).collect::<Vec<_>>(),
            ["https://cdn.example.com/1.jpg", "https://cdn.example.com/2.jpg"]
        );
        assert_eq!(p[0].headers, [("Referer".to_owned(), url.to_owned())]);
        let locked = parse_pages(&site(), r#"<script id="chapter-protector-data"></script>"#, url).unwrap_err();
        assert!(locked.to_string().contains("browser"));
    }
}
