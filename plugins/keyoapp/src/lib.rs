//! Keyoapp: one reader for every scanlation site built on Keyoapp.
//!
//! This is a template plugin. The app installs a copy per site, and the site's address
//! and settings come from the host through [`noctra_plugin_sdk::site`]. The settings are
//! the ones Keiyoushi's Keyoapp extensions use (see `tools/keiyoushi_sites.py`):
//!
//! | Option | Meaning |
//! |---|---|
//! | `variant` | `classic` (default): series pages and a client-side search list. `v2`: the newer layout with `?_ajax=` endpoints. |
//! | `popular_selector` | A site's own selector for its popular cards (classic). |
//!
//! Paid and upcoming chapters are left out. Novels are skipped.
//! Series and chapter keys are paths on the site, like `/series/solo-leveling/`.

use noctra_plugin_sdk::prelude::*;
use noctra_template_kit::{Site, clean_text, encode, multi_filter, parse_date, parse_status};
use serde::Deserialize;

const EXAMPLE: &str = "https://example.com";
const V2_PAGE_SIZE: u32 = 20;

pub struct Keyoapp {
    site: Site,
}

impl Source for Keyoapp {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "keyoapp".into(),
            name: "Keyoapp".into(),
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
        if self.v2() {
            return self.v2_list(page, "", Some("popular"), &Filters::default());
        }
        if page > 1 {
            return Ok(MangaPage::default());
        }
        let body = self.get(&format!("{}/", self.site.base))?;
        Ok(MangaPage { items: parse_popular(&self.site, &body), has_next: false })
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        if self.v2() {
            let body = self.get(&format!("{}/?_ajax=recent-chapters&page={page}", self.site.base))?;
            return Ok(parse_v2_latest(&self.site, &body));
        }
        if page > 1 {
            return Ok(MangaPage::default());
        }
        let body = self.get(&format!("{}/latest/", self.site.base))?;
        Ok(MangaPage { items: parse_cards(&self.site, &body, "div.grid > div.group"), has_next: false })
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        self.filtered_search(query, page, &Filters::default())
    }

    fn filters(&self) -> Result<Vec<Filter>> {
        if self.v2() {
            let body = self.get(&format!("{}/?browse=1", self.site.base)).unwrap_or_default();
            return Ok(parse_v2_filters(&body));
        }
        let genres = self.get(&format!("{}/series/", self.site.base)).map(|b| parse_genres(&b)).unwrap_or_default();
        Ok(classic_filters(genres))
    }

    fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
        if self.v2() {
            return self.v2_list(page, query, None, filters);
        }
        // The classic layout lists every series on one page and filters in the browser.
        if page > 1 {
            return Ok(MangaPage::default());
        }
        let mut url = format!("{}/series", self.site.base);
        if !query.trim().is_empty() {
            url.push_str(&format!("?q={}", encode(query.trim())));
        }
        let body = self.get(&url)?;
        Ok(MangaPage { items: parse_search(&self.site, &body, query, filters), has_next: false })
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        let body = self.get(&self.site.url(key))?;
        match self.v2() {
            true => parse_v2_details(&self.site, &body, key),
            false => parse_details(&self.site, &body, key),
        }
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        let now = noctra_plugin_sdk::now();
        if self.v2() {
            let slug = key.trim_matches('/').rsplit('/').next().unwrap_or_default();
            let url = format!("{}/?_chapters_html=1&series_slug={}", self.site.base, encode(slug));
            let reply: V2Chapters = self.xhr(&url)?.json()?;
            return Ok(parse_v2_chapters(&self.site, &reply.rows_html));
        }
        Ok(parse_chapters(&self.site, &self.get(&self.site.url(key))?, now))
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        let url = self.site.url(chapter_key);
        let body = self.get(&url)?;
        let urls = match self.v2() {
            true => parse_v2_pages(&self.site, &body),
            false => parse_pages(&body),
        };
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

export_source!(Keyoapp);

#[derive(Deserialize)]
struct V2Chapters {
    rows_html: String,
}

#[derive(Deserialize)]
struct V2Search {
    html: String,
    #[serde(default)]
    has_more: bool,
}

impl Keyoapp {
    fn v2(&self) -> bool {
        self.site.option("variant") == Some("v2")
    }

    fn get(&self, url: &str) -> Result<String> {
        Ok(http::get(url).header("Referer", format!("{}/", self.site.base)).send()?.text().to_owned())
    }

    fn xhr(&self, url: &str) -> Result<noctra_plugin_sdk::http::Response> {
        http::get(url)
            .header("Referer", format!("{}/", self.site.base))
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Accept", "application/json")
            .send()
    }

    fn v2_list(&self, page: u32, query: &str, sort: Option<&str>, filters: &Filters) -> Result<MangaPage> {
        let mut url = format!("{}/?_ajax=search", self.site.base);
        if !query.trim().is_empty() {
            url.push_str(&format!("&q={}", encode(query.trim())));
        }
        if let Some(sort) = sort {
            url.push_str(&format!("&sort={}", encode(sort)));
        }
        url.push_str(&format!("&offset={}", page.saturating_sub(1) * V2_PAGE_SIZE));
        // V2 filter ids are the site's own query parameters.
        for (param, value) in &filters.0 {
            for v in value.values.iter().filter(|v| !v.is_empty()) {
                url.push_str(&format!("&{}={}", encode(param), encode(v)));
            }
        }
        let reply: V2Search = self.xhr(&url)?.json()?;
        let doc = Html::parse_fragment(&reply.html);
        let mut items: Vec<MangaEntry> = Vec::new();
        for a in doc.select_all("a.group[href]")? {
            if is_novel(a) {
                continue;
            }
            let Some(title) = a.select_first("h2")?.and_then(clean_text) else { continue };
            let key = self.site.key(a.attr("href").unwrap_or_default());
            if items.iter().any(|i| i.key == key) {
                continue;
            }
            let cover =
                a.select_first("img")?.and_then(|i| i.attr("data-src").or(i.attr("src"))).map(|s| self.site.url(s));
            items.push(MangaEntry { key, title, cover_url: cover });
        }
        Ok(MangaPage { items, has_next: reply.has_more })
    }
}

// ---- classic layout ---------------------------------------------------------------

/// Whether a card or page is a novel, which Noctra can't show.
fn is_novel(el: ElementRef<'_>) -> bool {
    let attr_is = |e: ElementRef<'_>, name: &str| e.attr(name).is_some_and(|v| v.eq_ignore_ascii_case("novel"));
    attr_is(el, "data-type")
        || el.descendants().filter_map(ElementRef::wrap).any(|e| {
            attr_is(e, "data-type")
                || attr_is(e, "aria-label")
                || (e.value().name() == "span" && own(e).eq_ignore_ascii_case("novel"))
        })
}

/// The element's own text, trimmed.
fn own(el: ElementRef<'_>) -> String {
    el.children().filter_map(|c| c.value().as_text().map(|t| t.to_string())).collect::<String>().trim().to_owned()
}

/// The image of a `style="background-image: url(...)"`, asked at 480px wide.
fn style_image(site: &Site, el: ElementRef<'_>) -> Option<String> {
    let style = el.attr("style")?;
    let start = style.find("url(")? + 4;
    let rest = &style[start..];
    let end = rest.find(')')?;
    let raw = rest[..end].trim().trim_matches(|c| c == '\'' || c == '"');
    if raw.is_empty() {
        return None;
    }
    let url = site.url(raw);
    let sep = if url.contains('?') { '&' } else { '?' };
    Some(if url.contains("w=") { url } else { format!("{url}{sep}w=480") })
}

fn card(site: &Site, el: ElementRef<'_>) -> Option<MangaEntry> {
    let link = el.select_first("a[href]").ok().flatten()?;
    let title = link
        .attr("title")
        .map(noctra_plugin_sdk::text::collapse_whitespace)
        .filter(|t| !t.is_empty())
        .or_else(|| clean_text(link))
        .or_else(|| el.attr("title").map(noctra_plugin_sdk::text::collapse_whitespace).filter(|t| !t.is_empty()))?;
    let cover = el.select_first("[style*=background-image]").ok().flatten().and_then(|e| style_image(site, e));
    Some(MangaEntry { key: site.key(link.attr("href")?), title, cover_url: cover })
}

pub fn parse_cards(site: &Site, body: &str, css: &str) -> Vec<MangaEntry> {
    let doc = Html::parse_document(body);
    let mut items: Vec<MangaEntry> = Vec::new();
    for el in doc.select_all(css).unwrap_or_default() {
        if is_novel(el) {
            continue;
        }
        if let Some(entry) = card(site, el)
            && !items.iter().any(|i| i.key == entry.key)
        {
            items.push(entry);
        }
    }
    items
}

/// The "Popular" or "Trending" section of the home page.
pub fn parse_popular(site: &Site, body: &str) -> Vec<MangaEntry> {
    if let Some(css) = site.option("popular_selector").filter(|c| selector(c).is_ok()) {
        return parse_cards(site, body, css);
    }
    let doc = Html::parse_document(body);
    let headings = ["Popular", "Popularie", "Trending"];
    let mut items: Vec<MangaEntry> = Vec::new();
    for el in doc.select_all(".group.overflow-hidden.grid").unwrap_or_default() {
        // The card sits in a block right after a heading block that names the section.
        let in_section = el.ancestors().filter_map(ElementRef::wrap).any(|a| {
            a.prev_siblings()
                .filter_map(ElementRef::wrap)
                .next()
                .is_some_and(|p| p.value().name() == "div" && headings.iter().any(|h| p.text().any(|t| t.contains(h))))
        });
        if !in_section || is_novel(el) {
            continue;
        }
        if let Some(entry) = card(site, el)
            && !items.iter().any(|i| i.key == entry.key)
        {
            items.push(entry);
        }
    }
    items
}

const TYPES: &[(&str, &str)] =
    &[("manhwa", "Manhwa"), ("manhua", "Manhua"), ("manga", "Manga"), ("mangatoon", "Mangatoon"), ("comic", "Comic")];
const STATUSES: &[(&str, &str)] =
    &[("ongoing", "Ongoing"), ("completed", "Completed"), ("dropped", "Dropped"), ("hiatus", "Hiatus")];

pub fn classic_filters(genres: Vec<FilterOption>) -> Vec<Filter> {
    let mut out = Vec::new();
    if !genres.is_empty() {
        out.push(multi_filter("genre", "Genres", genres, false));
    }
    out.push(multi_filter("type", "Type", noctra_template_kit::options(TYPES), false));
    out.push(multi_filter("status", "Status", noctra_template_kit::options(STATUSES), false));
    out
}

/// Genres from the series page's `initializeDropdownMenu({ type: "genre", items: [...] })`.
pub fn parse_genres(body: &str) -> Vec<FilterOption> {
    let Some(start) = body.find("type: \"genre\"").or_else(|| body.find("type:\"genre\"")) else { return Vec::new() };
    let rest = &body[start..];
    let Some(items_at) = rest.find("items:") else { return Vec::new() };
    let rest = &rest[items_at..];
    let items = &rest[..rest.find(']').unwrap_or(rest.len())];
    let mut out: Vec<FilterOption> = Vec::new();
    for object in items.split('}') {
        let field = |name: &str| -> Option<String> {
            let at = object.find(&format!("{name}:"))? + name.len() + 1;
            let v = object[at..].trim_start();
            let quote = v.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'))?;
            let v = &v[1..];
            Some(v[..v.find(quote)?].to_owned())
        };
        if let (Some(name), Some(value)) = (field("displayName"), field("value"))
            && !value.is_empty()
            && !out.iter().any(|o| o.id == value)
        {
            out.push(FilterOption::new(value, name));
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// The series page's list, filtered here the way the site filters it in the browser.
pub fn parse_search(site: &Site, body: &str, query: &str, filters: &Filters) -> Vec<MangaEntry> {
    let doc = Html::parse_document(body);
    let query = query.trim().to_lowercase();
    let mut items: Vec<MangaEntry> = Vec::new();
    for el in doc.select_all("#searched_series_page > button").unwrap_or_default() {
        if is_novel(el) {
            continue;
        }
        let title = el.attr("title").unwrap_or_default();
        if !query.is_empty() && !title.to_lowercase().contains(&query) {
            continue;
        }
        let tags: Vec<String> =
            el.attr("tags").and_then(|t| serde_json::from_str(&t.replace("___", "'")).ok()).unwrap_or_default();
        let has_all = filters.included("genre").iter().all(|g| tags.iter().any(|t| t.eq_ignore_ascii_case(g)));
        let one_of = |id: &str, attr: &str| {
            let wanted = filters.included(id);
            wanted.is_empty() || wanted.iter().any(|w| el.attr(attr).is_some_and(|a| a.eq_ignore_ascii_case(w)))
        };
        if !has_all || !one_of("type", "data-type") || !one_of("status", "data-status") {
            continue;
        }
        if let Some(entry) = card(site, el)
            && !items.iter().any(|i| i.key == entry.key)
        {
            items.push(entry);
        }
    }
    items
}

/// The value block after a label such as "Status" in the series sidebar.
fn labelled_value(root: ElementRef<'_>, label: &str) -> Option<String> {
    for span in root.select_all("span").unwrap_or_default() {
        if !own(span).contains(label) {
            continue;
        }
        let holder = span.parent().and_then(ElementRef::wrap)?;
        let holder =
            if holder.value().name() == "div" { holder } else { holder.parent().and_then(ElementRef::wrap)? };
        if let Some(value) = holder.next_siblings().filter_map(ElementRef::wrap).find(|e| e.value().name() == "div") {
            return clean_text(value);
        }
    }
    None
}

pub fn parse_details(site: &Site, body: &str, key: &str) -> Result<MangaDetails> {
    let doc = Html::parse_document(body);
    let root = doc.root_element();
    let title = doc
        .select_first("div.grid > h1")?
        .and_then(clean_text)
        .or_else(|| doc.meta("og:title"))
        .ok_or_else(|| PluginError::parse("series title not found"))?;
    let cover = doc
        .select_first("div[class*=photoURL], div[style*=photoURL]")?
        .and_then(|e| style_image(site, e))
        .or_else(|| doc.meta("og:image"));
    let mut genres: Vec<String> = Vec::new();
    if let Some(kind) = labelled_value(root, "Type") {
        genres.push(capitalize(&kind));
    }
    for a in doc.select_all("a[href*='genre=']")? {
        let g = a.text_trimmed().trim_matches(|c| c == ',' || c == ' ').to_owned();
        if !g.is_empty() && !genres.iter().any(|x| x.eq_ignore_ascii_case(&g)) {
            genres.push(g);
        }
    }
    let description = {
        let paragraphs: Vec<String> = doc.select_all("#expand_content p")?.into_iter().filter_map(clean_text).collect();
        if paragraphs.is_empty() { doc.meta("og:description") } else { Some(paragraphs.join("\n\n")) }
    };
    Ok(MangaDetails {
        key: key.to_owned(),
        title,
        cover_url: cover,
        url: Some(site.url(key)),
        description,
        authors: labelled_value(root, "Author").into_iter().collect(),
        artists: labelled_value(root, "Artist").into_iter().collect(),
        genres,
        status: labelled_value(root, "Status").map(|s| status_word(&s)).unwrap_or_default(),
    })
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// "Ongoing series" and the like: the first word decides.
fn status_word(text: &str) -> PublishStatus {
    match text.split_whitespace().next().unwrap_or_default().to_lowercase().as_str() {
        "paused" => PublishStatus::Hiatus,
        word => parse_status(word),
    }
}

pub fn parse_chapters(site: &Site, body: &str, now: i64) -> Vec<ChapterEntry> {
    let doc = Html::parse_document(body);
    let mut out: Vec<ChapterEntry> = Vec::new();
    for row in doc.select_all("#chapters > a, #chapters > div").unwrap_or_default() {
        let upcoming =
            row.select_all(".text-sm span").unwrap_or_default().iter().any(|s| s.text_trimmed().contains("Upcoming"));
        let paid = row
            .select_all("img[alt]")
            .unwrap_or_default()
            .iter()
            .any(|i| i.attr("alt").is_some_and(|a| a.split_whitespace().any(|w| w == "Coin")));
        if upcoming || paid {
            continue;
        }
        let link = if row.value().name() == "a" { Some(row) } else { row.select_first("a[href]").ok().flatten() };
        let Some(href) = link.and_then(|a| a.attr("href")).map(str::trim).filter(|h| !h.is_empty()) else { continue };
        let key = site.key(href);
        if out.iter().any(|c| c.key == key) {
            continue;
        }
        let title = row.select_first(".text-sm").ok().flatten().and_then(clean_text);
        let date = row.select_first(".text-xs").ok().flatten().map(|e| e.text_trimmed());
        let number = title.as_deref().and_then(parse_chapter_number).or_else(|| parse_chapter_number(&key));
        out.push(ChapterEntry {
            url: Some(site.url(&key)),
            key,
            title,
            number,
            uploaded_at: date.and_then(|d| parse_date(&d, now)),
        });
    }
    out
}

/// Page images: `uid`s on the CDN the page's script names, or plain images on older sites.
pub fn parse_pages(body: &str) -> Vec<String> {
    let doc = Html::parse_document(body);
    let imgs = doc.select_all("#pages > img").unwrap_or_default();
    let uids: Vec<&str> = imgs.iter().filter_map(|i| i.attr("uid")).map(str::trim).filter(|u| !u.is_empty()).collect();
    if let Some(cdn) = cdn_host(body)
        && !uids.is_empty()
    {
        return uids.into_iter().map(|uid| format!("https://{cdn}/uploads/{uid}")).collect();
    }
    imgs.iter()
        .filter_map(|i| i.attr("data-lazy-src").or(i.attr("data-src")).or(i.attr("src")))
        .map(str::trim)
        .filter(|s| s.contains("keyoapp.com"))
        .map(|s| if s.starts_with("//") { format!("https:{s}") } else { s.to_owned() })
        .collect()
}

/// The host in ``realUrl = `https://${...}cdn.example.com/...` ``, with template parts removed.
fn cdn_host(body: &str) -> Option<String> {
    let at = body.find("realUrl")?;
    let rest = body[at + "realUrl".len()..].trim_start().strip_prefix('=')?.trim_start().strip_prefix('`')?;
    let template = &rest[..rest.find('`')?];
    let after = &template[template.find("//")? + 2..];
    let mut host = after[..after.find('/').unwrap_or(after.len())].to_owned();
    while let Some(start) = host.find("${") {
        let end = host[start..].find('}').map(|e| start + e + 1).unwrap_or(host.len());
        host.replace_range(start..end, "");
    }
    Some(host).filter(|h| !h.is_empty())
}

// ---- v2 layout --------------------------------------------------------------------

pub fn parse_v2_latest(site: &Site, body: &str) -> MangaPage {
    let doc = Html::parse_document(body);
    let mut items: Vec<MangaEntry> = Vec::new();
    for card in doc.select_all("article.ru-card").unwrap_or_default() {
        if is_novel(card) {
            continue;
        }
        let Some(link) = card.select_first("h2.ru-title > a").ok().flatten() else { continue };
        let Some(href) = link.attr("href") else { continue };
        let key = site.key(href);
        if items.iter().any(|i| i.key == key) {
            continue;
        }
        let cover =
            card.select_first("img.ru-cover-img").ok().flatten().and_then(|i| i.attr("data-src")).map(|s| site.url(s));
        items.push(MangaEntry { key, title: link.text_trimmed(), cover_url: cover });
    }
    let has_next =
        doc.select_all("button[aria-label^=Next]").unwrap_or_default().iter().any(|b| b.attr("disabled").is_none());
    MangaPage { items, has_next }
}

/// The browse page's filter menus; each one's query parameter is its filter id.
pub fn parse_v2_filters(body: &str) -> Vec<Filter> {
    let doc = Html::parse_document(body);
    let mut out = Vec::new();
    for group in doc.select_all("[id^=fsel-]").unwrap_or_default() {
        let Some(id) = group.attr("id") else { continue };
        if id.ends_with("-label") {
            continue;
        }
        let mut param: Option<String> = None;
        let mut options: Vec<FilterOption> = Vec::new();
        for a in group.select_all("a[role=option][href]").unwrap_or_default() {
            let href = a.attr("href").unwrap_or_default();
            let query = href.split_once('?').map(|(_, q)| q).unwrap_or_default();
            let Some((key, value)) = query
                .split('&')
                .filter_map(|kv| kv.split_once('=').or(Some((kv, ""))))
                .find(|(k, _)| *k != "browse" && !k.is_empty())
            else {
                continue;
            };
            let key = percent_decode(key);
            let value = percent_decode(value);
            if value == "novel" {
                continue;
            }
            param.get_or_insert(key);
            let name = capitalize(&a.text_trimmed());
            options.push(FilterOption::new(value, name));
        }
        let Some(param) = param else { continue };
        if options.is_empty() {
            continue;
        }
        let name = doc
            .select_first(&format!("#{id}-label"))
            .ok()
            .flatten()
            .and_then(clean_text)
            .unwrap_or_else(|| capitalize(param.trim_end_matches("[]")));
        out.push(if param.ends_with("[]") {
            Filter::Multi { id: param, name, options, can_exclude: false }
        } else {
            let default = options.first().map(|o| o.id.clone());
            Filter::Select { id: param, name, options, default }
        });
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'+', _) => out.push(b' '),
            (b'%', Some(b)) => {
                out.push(b);
                i += 2;
            }
            (b, _) => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_v2_details(site: &Site, body: &str, key: &str) -> Result<MangaDetails> {
    let doc = Html::parse_document(body);
    let title = doc
        .select_first("h1")?
        .and_then(clean_text)
        .or_else(|| doc.meta("og:title"))
        .ok_or_else(|| PluginError::parse("series title not found"))?;
    let byline = doc.select_first("p.l2-by")?.and_then(clean_text).map(|b| b.trim_start_matches("By ").to_owned());
    let meta = |label: &str| -> Option<String> {
        for span in doc.select_all("span.text-xs").unwrap_or_default() {
            if own(span).contains(label)
                && let Some(value) = span
                    .parent()
                    .and_then(|p| p.next_siblings().filter_map(ElementRef::wrap).next())
                    .and_then(clean_text)
            {
                return Some(value);
            }
        }
        for person in doc.select_all(".l3-person").unwrap_or_default() {
            let role = person.select_first(".l3-role").ok().flatten().map(own).unwrap_or_default();
            if role.contains(label) {
                return person.select_first(".truncate").ok().flatten().and_then(clean_text);
            }
        }
        None
    };
    let author =
        meta("Author").or_else(|| byline.as_deref().map(|b| b.split(',').next().unwrap_or(b).trim().to_owned()));
    let artist = meta("Artist").or_else(|| {
        byline.as_deref().and_then(|b| b.split_once(',')).map(|(_, a)| a.trim().to_owned()).filter(|a| !a.is_empty())
    });
    let status = doc
        .root_element()
        .descendants()
        .filter_map(ElementRef::wrap)
        .map(own)
        .find(|t| {
            let first = t.split_whitespace().next().unwrap_or_default().to_lowercase();
            let rest = t.split_whitespace().skip(1).collect::<Vec<_>>().join(" ").to_lowercase();
            ["ongoing", "completed", "dropped", "paused", "hiatus"].contains(&first.as_str())
                && (rest.is_empty() || rest == "series")
        })
        .map(|s| status_word(&s))
        .unwrap_or_default();
    let description = doc.select_first("#series-desc")?.and_then(|d| {
        let paragraphs: Vec<String> =
            d.select_all("p").unwrap_or_default().into_iter().filter_map(clean_text).collect();
        if paragraphs.is_empty() { clean_text(d) } else { Some(paragraphs.join("\n\n")) }
    });
    let genres = doc.select_all("a[href*='?browse&tag']")?.into_iter().filter_map(clean_text).collect();
    Ok(MangaDetails {
        key: key.to_owned(),
        title,
        cover_url: doc.meta("og:image"),
        url: Some(site.url(key)),
        description,
        authors: author.into_iter().collect(),
        artists: artist.into_iter().collect(),
        genres,
        status,
    })
}

pub fn parse_v2_chapters(site: &Site, rows_html: &str) -> Vec<ChapterEntry> {
    let doc = Html::parse_fragment(rows_html);
    let mut out: Vec<ChapterEntry> = Vec::new();
    for row in doc.select_all("a.chapter-row[href]").unwrap_or_default() {
        if row.attr("data-ch-locked") == Some("1") {
            continue;
        }
        let key = site.key(row.attr("href").unwrap_or_default());
        if out.iter().any(|c| c.key == key) {
            continue;
        }
        let title = row.attr("data-ch-label").map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned);
        let number = title.as_deref().and_then(parse_chapter_number).or_else(|| parse_chapter_number(&key));
        out.push(ChapterEntry {
            url: Some(site.url(&key)),
            key,
            title,
            number,
            uploaded_at: row.attr("data-ch-date").and_then(|d| d.trim().parse().ok()),
        });
    }
    out
}

pub fn parse_v2_pages(site: &Site, body: &str) -> Vec<String> {
    let doc = Html::parse_document(body);
    doc.select_all("#strip-reader img.reader-page")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| i.attr("src").or(i.attr("data-src")))
        .map(|s| site.url(s.trim()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn site() -> Site {
        Site::new("https://example.com", BTreeMap::new())
    }

    #[test]
    fn popular_and_cards() {
        let html = r#"<div><div><h2>Popular Today</h2></div>
            <div><div class="group overflow-hidden grid">
              <a href="https://example.com/series/solo/" title="Solo Leveling"></a>
              <div style="background-image: url('https://cdn.example.com/c/solo.jpg')"></div></div>
            <div class="group overflow-hidden grid"><a href="/series/novel/" title="A Novel"></a><span>Novel</span></div></div>
            <div><h2>Latest</h2></div><div><div class="group overflow-hidden grid"><a href="/series/x/" title="X"></a></div></div></div>"#;
        let items = parse_popular(&site(), html);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, "/series/solo/");
        assert_eq!(items[0].cover_url.as_deref(), Some("https://cdn.example.com/c/solo.jpg?w=480"));
    }

    #[test]
    fn classic_search_filters_in_page() {
        let html = r#"<div id="searched_series_page">
            <button title="Solo Leveling" tags='["Action","Fantasy"]' data-type="manhwa" data-status="completed"><a href="/series/solo/"></a></button>
            <button title="Omniscient Reader" tags='["Action"]' data-type="manhwa" data-status="ongoing"><a href="/series/orv/"></a></button>
            <button title="Light Novel" data-type="novel"><a href="/series/ln/"></a></button></div>"#;
        let all = parse_search(&site(), html, "", &Filters::default());
        assert_eq!(all.len(), 2);
        let solo = parse_search(&site(), html, "solo", &Filters::default());
        assert_eq!(solo[0].title, "Solo Leveling");
        let fantasy = parse_search(&site(), html, "", &Filters::default().with("genre", &["fantasy"]));
        assert_eq!(fantasy.len(), 1);
        let ongoing = parse_search(&site(), html, "", &Filters::default().with("status", &["ongoing"]));
        assert_eq!(ongoing[0].key, "/series/orv/");
    }

    #[test]
    fn genres_from_script() {
        let body = r#"<script>initializeDropdownMenu({ type: "genre", items: [{displayName: "Action", value: 'action'}, {displayName: "Slice of Life", value: "slice-of-life"}] })</script>"#;
        assert_eq!(
            parse_genres(body),
            [FilterOption::new("action", "Action"), FilterOption::new("slice-of-life", "Slice of Life")]
        );
    }

    #[test]
    fn details_and_chapters() {
        let html = r#"<div class="grid"><h1> Solo Leveling </h1></div>
            <div style="--photoURL:url(https://cdn.example.com/c/solo.jpg)"></div>
            <div><div><span>Status</span></div><div>Ongoing</div></div>
            <div><div><span>Author</span></div><div>Chugong</div></div>
            <div><div><span>Type</span></div><div>manhwa</div></div>
            <a href="/series?genre=action">Action,</a>
            <div id="expand_content"><p>First.</p><p>Second.</p></div>
            <div id="chapters">
              <a href="/chapter/solo-201/"><span class="text-sm">Chapter 201</span><span class="text-xs">2 days ago</span></a>
              <a href="/chapter/solo-202/"><span class="text-sm">Chapter 202</span><img alt="Coin icon"></a>
              <div><a href="/chapter/solo-203/"></a><div class="text-sm"><span>Upcoming</span></div></div>
            </div>"#;
        let d = parse_details(&site(), html, "/series/solo/").unwrap();
        assert_eq!(d.title, "Solo Leveling");
        assert_eq!(d.status, PublishStatus::Ongoing);
        assert_eq!(d.authors, ["Chugong"]);
        assert_eq!(d.genres, ["Manhwa", "Action"]);
        assert_eq!(d.description.as_deref(), Some("First.\n\nSecond."));
        let ch = parse_chapters(&site(), html, 2_000_000_000);
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].number, Some(201.0));
        assert_eq!(ch[0].uploaded_at, Some(2_000_000_000 - 2 * 86_400));
    }

    #[test]
    fn pages_from_cdn() {
        let body = r#"<script>const realUrl = `https://${a}cdn.example.org/x/${uid}`;</script>
            <div id="pages"><img uid="abc"><img uid="def"></div>"#;
        assert_eq!(parse_pages(body), ["https://cdn.example.org/uploads/abc", "https://cdn.example.org/uploads/def"]);
    }

    #[test]
    fn v2() {
        let rows = r#"<a class="chapter-row" href="/solo/chapter-2" data-ch-label="Chapter 2" data-ch-date="1700000000"></a>
            <a class="chapter-row" href="/solo/chapter-3" data-ch-label="Chapter 3" data-ch-locked="1"></a>"#;
        let ch = parse_v2_chapters(&site(), rows);
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].uploaded_at, Some(1_700_000_000));
        let browse = r#"<span id="fsel-genre-label">Genres</span><div id="fsel-genre">
              <a role="option" href="/?browse=1&genre%5B%5D=action">action</a><a role="option" href="/?browse=1&genre%5B%5D=drama">drama</a></div>
            <div id="fsel-type"><a role="option" href="/?browse=1&type=">all</a><a role="option" href="/?browse=1&type=manhwa">manhwa</a>
              <a role="option" href="/?browse=1&type=novel">novel</a></div>"#;
        let f = parse_v2_filters(browse);
        assert_eq!(f.len(), 2);
        assert!(
            matches!(&f[0], Filter::Multi { id, name, options, .. } if id == "genre[]" && name == "Genres" && options[0].name == "Action")
        );
        assert!(matches!(&f[1], Filter::Select { options, .. } if options.len() == 2));
    }
}
