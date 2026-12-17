//! A source plugin driven by a recipe: a JSON file naming the site's
//! addresses and the CSS selectors for its series, chapters and pages.
//!
//! `cargo xtask plugins` builds this crate once per file in `sources/`, so
//! each recipe becomes its own ordinary plugin, and once more as the `recipe`
//! template, which runs recipes made in the app: each installed copy gets its
//! recipe from the app through `noctra_plugin_sdk::site()`. Parsing is plain functions of
//! the page HTML, tested below without a network.

pub mod format;

use format::{Pick, Recipe};
use noctra_plugin_sdk::prelude::*;
use noctra_plugin_sdk::text::collapse_whitespace;
use std::sync::OnceLock;

const RECIPE_JSON: &str = include_str!(concat!(env!("OUT_DIR"), "/recipe.json"));

fn recipe() -> &'static Recipe {
    static RECIPE: OnceLock<Recipe> = OnceLock::new();
    // The build checks built-in recipes and the app checks the ones it makes before
    // installing them, so this cannot fail in a published plugin.
    RECIPE.get_or_init(|| {
        let site = noctra_plugin_sdk::site();
        Recipe::for_site(RECIPE_JSON, site.as_ref()).unwrap_or_else(|e| panic!("invalid recipe: {e}"))
    })
}

pub struct RecipeSource;

impl Source for RecipeSource {
    fn info() -> SourceInfo {
        let r = recipe();
        SourceInfo {
            id: r.id.clone(),
            name: r.name.clone(),
            version: r.version.clone(),
            base_url: r.base_url.clone(),
            lang: r.lang.clone(),
            nsfw: r.nsfw,
            supports_latest: r.latest.is_some(),
        }
    }

    fn new() -> Self {
        Self
    }

    fn popular(&self, page: u32) -> Result<MangaPage> {
        let r = recipe();
        parse_list(r, &fetch(r, &fill(r, &r.popular, page, ""))?, page)
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        let r = recipe();
        let Some(latest) = &r.latest else { return Err(PluginError::Unsupported { method: "latest".into() }) };
        parse_list(r, &fetch(r, &fill(r, latest, page, ""))?, page)
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        let r = recipe();
        parse_list(r, &fetch(r, &fill(r, &r.search, page, query))?, page)
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        let r = recipe();
        parse_details(r, &fetch(r, &absolute_url(&r.base_url, key))?, key)
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        let r = recipe();
        let url = match &r.chapters.url {
            Some(template) => chapter_list_url(r, template, key),
            None => absolute_url(&r.base_url, key),
        };
        let body = if r.chapters.post { post(r, &url)? } else { fetch(r, &url)? };
        parse_chapters(r, &body, noctra_plugin_sdk::now())
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        let r = recipe();
        parse_pages(r, &fetch(r, &absolute_url(&r.base_url, chapter_key))?)
    }
}

export_source!(RecipeSource);

fn fetch(r: &Recipe, url: &str) -> Result<String> {
    send(r, http::get(url))
}

fn post(r: &Recipe, url: &str) -> Result<String> {
    send(r, http::post(url, "").header("X-Requested-With", "XMLHttpRequest"))
}

fn send(r: &Recipe, mut req: http::RequestBuilder) -> Result<String> {
    if !r.headers.keys().any(|k| k.eq_ignore_ascii_case("referer")) {
        req = req.header("Referer", r.base_url.clone());
    }
    for (name, value) in &r.headers {
        req = req.header(name.clone(), value.clone());
    }
    Ok(req.send()?.text().to_owned())
}

/// Fills `{url}` (the series address, ending in "/") and `{1}`, `{2}`… (its path parts).
pub fn chapter_list_url(r: &Recipe, template: &str, key: &str) -> String {
    let url = absolute_url(&r.base_url, key);
    let path = url.split("://").nth(1).and_then(|rest| rest.split_once('/')).map_or("", |(_, p)| p);
    let path = path.split(['?', '#']).next().unwrap_or("");
    // `{url}` always ends in "/", so "{url}ajax/chapters/" works with or without one.
    let slashed = if url.ends_with('/') { url.clone() } else { format!("{url}/") };
    let mut out = template.replace("{url}", &slashed);
    for (i, part) in path.split('/').filter(|p| !p.is_empty()).enumerate() {
        out = out.replace(&format!("{{{}}}", i + 1), part);
    }
    absolute_url(&r.base_url, &out)
}

/// Fills `{page}` and `{query}` into an address template.
pub fn fill(r: &Recipe, template: &str, page: u32, query: &str) -> String {
    absolute_url(&r.base_url, &template.replace("{page}", &page.to_string()).replace("{query}", &encode(query)))
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// ---- reading elements -------------------------------------------------------

/// The element a pick points at: a match inside `el`, or `el` itself.
fn target<'a>(el: ElementRef<'a>, pick: &Pick) -> Result<Option<ElementRef<'a>>> {
    match &pick.css {
        Some(css) => el.select_first(css),
        None => Ok(Some(el)),
    }
}

fn read(el: ElementRef<'_>, pick: &Pick) -> Option<String> {
    let value = match &pick.attr {
        Some(attr) => el.attr(attr).map(collapse_whitespace),
        None => Some(el.text_trimmed()),
    };
    value.filter(|v| !v.is_empty())
}

/// Text (or attribute) of the first match of `rule`.
fn text(el: ElementRef<'_>, rule: Option<&String>) -> Result<Option<String>> {
    let Some(rule) = rule else { return Ok(None) };
    let pick = Pick::new(rule);
    Ok(target(el, &pick)?.and_then(|t| read(t, &pick)))
}

/// Text (or attribute) of every match of `rule`, without blanks or repeats.
fn texts(el: ElementRef<'_>, rule: Option<&String>) -> Result<Vec<String>> {
    let Some(rule) = rule else { return Ok(Vec::new()) };
    let pick = Pick::new(rule);
    let found = match &pick.css {
        Some(css) => el.select_all(css)?,
        None => vec![el],
    };
    let mut out: Vec<String> = Vec::new();
    for value in found.into_iter().filter_map(|t| read(t, &pick)) {
        // "Author A, Author B" in one element counts as two.
        for part in value.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            if !out.iter().any(|o| o == part) {
                out.push(part.to_owned());
            }
        }
    }
    Ok(out)
}

/// An image address: the picked attribute, or the usual lazy-loading ones, then `src`.
fn image(r: &Recipe, el: ElementRef<'_>, pick: &Pick) -> Option<String> {
    let candidates: &[&str] = match &pick.attr {
        Some(attr) => &[attr.as_str()],
        None => &["data-src", "data-lazy-src", "data-original", "src"],
    };
    candidates
        .iter()
        .filter_map(|a| el.attr(a))
        .map(str::trim)
        .find(|v| !v.is_empty() && !v.starts_with("data:"))
        .map(|v| absolute_url(&r.base_url, v))
}

fn image_in(r: &Recipe, el: ElementRef<'_>, rule: &str) -> Result<Option<String>> {
    let pick = Pick::new(rule);
    Ok(target(el, &pick)?.and_then(|t| image(r, t, &pick)))
}

/// A link's address, relative to the site when it is on the site.
fn href<'a>(r: &Recipe, el: ElementRef<'a>, rule: Option<&String>) -> Result<Option<(ElementRef<'a>, String)>> {
    let pick = rule.map_or(Pick { css: None, attr: None }, |r| Pick::new(r));
    let Some(link) = target(el, &pick)? else { return Ok(None) };
    let attr = pick.attr.as_deref().unwrap_or("href");
    let Some(href) = link.attr(attr).map(str::trim).filter(|h| !h.is_empty() && !h.starts_with('#')) else {
        return Ok(None);
    };
    let base = r.base_url.trim_end_matches('/');
    let key = href.strip_prefix(base).filter(|k| k.starts_with('/')).unwrap_or(href);
    Ok(Some((link, key.to_owned())))
}

// ---- pages of the site -------------------------------------------------------

pub fn parse_list(r: &Recipe, body: &str, page: u32) -> Result<MangaPage> {
    let doc = Html::parse_document(body);
    let rules = &r.list;
    let mut items: Vec<MangaEntry> = Vec::new();
    for card in doc.select_all(&rules.item)? {
        let Some((link, key)) = href(r, card, rules.link.as_ref())? else { continue };
        if items.iter().any(|i| i.key == key) {
            continue;
        }
        let title = match text(card, rules.title.as_ref())? {
            Some(t) => t,
            None => link
                .attr("title")
                .map(collapse_whitespace)
                .filter(|t| !t.is_empty())
                .or_else(|| Some(link.text_trimmed()).filter(|t| !t.is_empty()))
                .or_else(|| {
                    card.select_first("img").ok().flatten().and_then(|i| i.attr("alt")).map(collapse_whitespace)
                })
                .unwrap_or_default(),
        };
        if title.is_empty() {
            continue;
        }
        let cover = image_in(r, card, rules.cover.as_deref().unwrap_or("img"))?;
        items.push(MangaEntry { key, title, cover_url: cover });
    }
    let has_next = match &rules.next_page {
        Some(css) => doc.root_element().select_first(Pick::new(css).css.as_deref().unwrap_or(css))?.is_some(),
        // Without a rule, keep going while pages have results.
        None => !items.is_empty() && page < 500,
    };
    Ok(MangaPage { items, has_next })
}

pub fn parse_details(r: &Recipe, body: &str, key: &str) -> Result<MangaDetails> {
    let doc = Html::parse_document(body);
    let root = doc.root_element();
    let d = &r.details;
    let title = text(root, d.title.as_ref())?
        .or_else(|| doc.meta("og:title"))
        .or_else(|| doc.text_of("h1").ok().flatten())
        .ok_or_else(|| PluginError::parse("series title not found (set details.title)"))?;
    let cover = match &d.cover {
        Some(rule) => image_in(r, root, rule)?,
        None => None,
    }
    .or_else(|| doc.meta("og:image"));
    // The first match that reads as a status ("Status: Ongoing" or "Ongoing"),
    // so a rule like "label + div" can cover several labelled fields.
    let status = texts(root, d.status.as_ref())?
        .iter()
        .map(|s| PublishStatus::parse(s.rsplit(':').next().unwrap_or(s)))
        .find(|s| *s != PublishStatus::Unknown)
        .unwrap_or_default();
    Ok(MangaDetails {
        key: key.to_owned(),
        title,
        cover_url: cover,
        url: Some(absolute_url(&r.base_url, key)),
        description: text(root, d.description.as_ref())?.or_else(|| doc.meta("og:description")),
        authors: texts(root, d.authors.as_ref())?,
        artists: texts(root, d.artists.as_ref())?,
        genres: texts(root, d.genres.as_ref())?,
        status,
    })
}

pub fn parse_chapters(r: &Recipe, body: &str, now: i64) -> Result<Vec<ChapterEntry>> {
    let doc = Html::parse_document(body);
    let rules = &r.chapters;
    let mut out: Vec<ChapterEntry> = Vec::new();
    for row in doc.select_all(&rules.item)? {
        let Some((link, key)) = href(r, row, rules.link.as_ref())? else { continue };
        if out.iter().any(|c| c.key == key) {
            continue;
        }
        let title = text(row, rules.title.as_ref())?.or_else(|| Some(link.text_trimmed()).filter(|t| !t.is_empty()));
        let number = title.as_deref().and_then(parse_chapter_number).or_else(|| parse_chapter_number(&key));
        let uploaded_at = text(row, rules.date.as_ref())?.and_then(|d| parse_date(&d, now));
        out.push(ChapterEntry { url: Some(absolute_url(&r.base_url, &key)), key, title, number, uploaded_at });
    }
    if rules.oldest_first {
        out.reverse();
    }
    Ok(out)
}

pub fn parse_pages(r: &Recipe, body: &str) -> Result<Vec<PageEntry>> {
    let mut urls: Vec<String> = Vec::new();
    if let Some(marker) = &r.pages.script {
        for url in script_list(body, marker) {
            let url = absolute_url(&r.base_url, &url);
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
    }
    if let Some(rule) = r.pages.image.as_ref().filter(|_| urls.is_empty()) {
        let doc = Html::parse_document(body);
        let pick = Pick::new(rule);
        let css = pick.css.as_deref().unwrap_or("img");
        for img in doc.select_all(css)? {
            if let Some(url) = image(r, img, &pick)
                && !urls.contains(&url)
            {
                urls.push(url);
            }
        }
    }
    if urls.is_empty() {
        return Err(PluginError::parse("no page images found (check pages.image)"));
    }
    let referer = vec![("Referer".to_owned(), r.base_url.clone())];
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(i, url)| PageEntry { index: i as u32, url, headers: referer.clone() })
        .collect())
}

/// The quoted strings in the first `[...]` after `marker`, unescaped.
pub fn script_list(body: &str, marker: &str) -> Vec<String> {
    let Some(start) = body.find(marker).map(|i| i + marker.len()) else { return Vec::new() };
    let rest = &body[start..];
    let rest = rest.find('[').map_or(rest, |i| &rest[i + 1..]);
    let mut out = Vec::new();
    let mut chars = rest.chars();
    let mut current: Option<(char, String)> = None;
    while let Some(c) = chars.next() {
        match &mut current {
            None if c == ']' => break,
            None if c == '"' || c == '\'' => current = Some((c, String::new())),
            None => {}
            Some((quote, s)) if c == *quote => {
                if !s.trim().is_empty() {
                    out.push(s.trim().to_owned());
                }
                current = None;
            }
            Some((_, s)) if c == '\\' => {
                if let Some(next) = chars.next() {
                    s.push(next);
                }
            }
            Some((_, s)) => s.push(c),
        }
    }
    out
}

// ---- dates ---------------------------------------------------------------------

/// Relative dates ("3 days ago") and the common absolute ones:
/// "2026-12-05", "December 5, 2026", "Dec 5, 2026", "5 December 2026", "12/05/2026".
pub fn parse_date(label: &str, now: i64) -> Option<i64> {
    if let Some(t) = parse_relative_date(label, now) {
        return Some(t);
    }
    // "Feb-25-2018" reads like "Feb 25 2018"; all-digit "2026-12-05" keeps its dashes.
    let has_month = label.chars().any(|c| c.is_ascii_alphabetic());
    let cleaned: String =
        label.chars().map(|c| if c == ',' || c == '.' || (c == '-' && has_month) { ' ' } else { c }).collect();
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
            (p.get(2).and_then(|s| num(s))?, p.first().and_then(|s| num(s))?, p.get(1).and_then(|s| num(s))?)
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

    fn example() -> Recipe {
        Recipe::parse(include_str!("../example.json")).unwrap()
    }

    #[test]
    fn list() {
        let html = r#"
            <div class="card"><a href="https://example.com/series/solo"><img data-src="/c/solo.webp" src="data:x"><h3> Solo
              Leveling </h3></a></div>
            <div class="card"><a href="/series/omni"><img src="/c/omni.webp"></a><h3>Omniscient</h3></div>
            <div class="card"><a href="/series/omni"><h3>Omniscient again</h3></a></div>
            <div class="card"><span>no link</span></div>
            <a class="next" href="?page=2">Next</a>"#;
        let page = parse_list(&example(), html, 1).unwrap();
        assert!(page.has_next);
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].key, "/series/solo");
        assert_eq!(page.items[0].title, "Solo Leveling");
        assert_eq!(page.items[0].cover_url.as_deref(), Some("https://example.com/c/solo.webp"));
        assert_eq!(page.items[1].title, "Omniscient");
    }

    #[test]
    fn details() {
        let html = r#"<head><meta property="og:description" content="From og"></head>
            <h1>Solo Leveling</h1><div class="thumb"><img src="/c/solo.webp"></div>
            <span class="author">Chugong, DUBU</span><span class="status">Status: Completed</span>
            <div class="genres"><a>Action</a><a>Fantasy</a><a>Action</a></div>"#;
        let d = parse_details(&example(), html, "/series/solo").unwrap();
        assert_eq!(d.title, "Solo Leveling");
        assert_eq!(d.authors, ["Chugong", "DUBU"]);
        assert_eq!(d.genres, ["Action", "Fantasy"]);
        assert_eq!(d.status, PublishStatus::Completed);
        assert_eq!(d.description.as_deref(), Some("From og"));
        assert_eq!(d.url.as_deref(), Some("https://example.com/series/solo"));
    }

    #[test]
    fn chapters() {
        let html = r#"<ul class="chapters">
            <li><a href="/series/solo/chapter-201"><span class="name">Chapter 201 - The End</span><span class="date">2 days ago</span></a></li>
            <li><a href="/series/solo/chapter-200.5"><span class="name">Ch. 200.5</span><span class="date">December 5, 2026</span></a></li>
            <li><a href="/series/solo/chapter-200">Extra</a></li></ul>"#;
        let now = 2_000_000_000;
        let ch = parse_chapters(&example(), html, now).unwrap();
        assert_eq!(ch.len(), 3);
        assert_eq!(ch[0].number, Some(201.0));
        assert_eq!(ch[0].uploaded_at, Some(now - 2 * 86_400));
        assert_eq!(ch[1].number, Some(200.5));
        assert_eq!(ch[1].uploaded_at, Some(days_from_civil(2026, 12, 5) * 86_400));
        assert_eq!(ch[2].title.as_deref(), Some("Extra"));
        assert_eq!(ch[2].number, Some(200.0));
    }

    /// A recipe as the app's plugin maker writes it (NoctraReader core, plugins/maker.rs),
    /// on the pages its tests learn from: the two must keep agreeing.
    #[test]
    fn made_in_the_app() {
        let r = Recipe::parse(
            r##"{"id":"made-moonlit-example","name":"Moonlit Comics","version":"1.0.0",
                "description":"Made in Noctra for moonlit.example","lang":"en","base_url":"https://moonlit.example",
                "popular":"/series?page={page}","search":"/find?keyword={query}&page={page}",
                "list":{"item":"div.grid div.card","link":"a.cover","title":"h3.name","next_page":"a[rel=next]"},
                "chapters":{"item":"#chapters li.row","link":"a"},"pages":{"image":"div.reader img"}}"##,
        )
        .unwrap();
        let results = r#"<div class="grid">
            <div class="card"><a class="cover" href="/series/blue-moon"><img src="/c/1.jpg" alt="Blue Moon"></a>
              <a href="/genre/action">Action</a><h3 class="name">Blue Moon</h3></div>
            <div class="card"><a class="cover" href="/series/red-sun"><img src="/c/2.jpg"></a><h3 class="name">Red Sun</h3></div>
            </div><a rel="next" href="?page=2">Next</a>"#;
        let list = parse_list(&r, results, 1).unwrap();
        assert_eq!(list.items.len(), 2);
        assert_eq!((list.items[0].key.as_str(), list.items[0].title.as_str()), ("/series/blue-moon", "Blue Moon"));
        assert!(list.has_next);
        let series = r#"<h1>Blue Moon</h1><a href="/series/blue-moon/chapter-1">Read first</a><ul id="chapters">
            <li class="row"><a href="/series/blue-moon/chapter-2">Chapter 2</a></li>
            <li class="row"><a href="/series/blue-moon/chapter-1">Chapter 1</a></li></ul>"#;
        let chapters = parse_chapters(&r, series, 0).unwrap();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0].number, Some(2.0));
        let chapter = r#"<div class="reader"><img data-src="/p/1.webp"><img data-src="/p/2.webp"></div>"#;
        assert_eq!(parse_pages(&r, chapter).unwrap()[1].url, "https://moonlit.example/p/2.webp");
    }

    #[test]
    fn pages() {
        let html = r#"<div class="reader"><img src="/p/1.jpg"><img data-src="https://cdn.example.com/2.jpg" src="data:,"><img src="/p/1.jpg"></div>"#;
        let p = parse_pages(&example(), html).unwrap();
        assert_eq!(
            p.iter().map(|p| p.url.as_str()).collect::<Vec<_>>(),
            ["https://example.com/p/1.jpg", "https://cdn.example.com/2.jpg"]
        );
        assert!(parse_pages(&example(), "<p>nothing</p>").is_err());
    }

    #[test]
    fn script_lists() {
        let body = r#"<script>var a=1; var thzq=['https://i.x/1.jpg', "https:\/\/i.x\/2.jpg",];</script>"#;
        assert_eq!(script_list(body, "var thzq="), ["https://i.x/1.jpg", "https://i.x/2.jpg"]);
        assert!(script_list(body, "var nope").is_empty());
    }

    #[test]
    fn chapter_list_addresses() {
        let r = example();
        assert_eq!(
            chapter_list_url(&r, "{url}ajax/chapters/", "/manga/solo/"),
            "https://example.com/manga/solo/ajax/chapters/"
        );
        assert_eq!(
            chapter_list_url(&r, "{url}ajax/chapters/", "/manga/solo"),
            "https://example.com/manga/solo/ajax/chapters/"
        );
        assert_eq!(
            chapter_list_url(&r, "/series/{2}/full-chapter-list", "/series/01ABC/Solo"),
            "https://example.com/series/01ABC/full-chapter-list"
        );
    }

    #[test]
    fn addresses() {
        let r = example();
        assert_eq!(fill(&r, &r.search, 2, "solo leveling!"), "https://example.com/series?page=2&s=solo+leveling%21");
    }

    #[test]
    fn dates() {
        let day = |y, m, d| Some(days_from_civil(y, m, d) * 86_400);
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(parse_date("2026-12-05", 0), day(2026, 12, 5));
        assert_eq!(parse_date("Dec 5, 2026", 0), day(2026, 12, 5));
        assert_eq!(parse_date("5 December 2026", 0), day(2026, 12, 5));
        assert_eq!(parse_date("12/05/2026", 0), day(2026, 12, 5));
        assert_eq!(parse_date("Feb-25-2018", 0), day(2018, 2, 25));
        assert_eq!(parse_date("someday", 0), None);
    }
}
