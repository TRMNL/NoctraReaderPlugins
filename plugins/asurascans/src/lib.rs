//! Asura Scans source.
//!
//! Site layout (December 2026):
//! * `/browse?page=N[&search=Q]` lists `div.series-card` items.
//! * `/comics/<slug>-<id>` is a series page with chapter links
//!   `/comics/<slug>-<id>/chapter/<n>`.
//! * Chapter pages reference full-size images on `cdn.asurascans.com`.
//!
//! Series and chapter pages are behind Cloudflare. The host reports the
//! challenge and the app lets the user solve it in a WebView.

use noctra_plugin_sdk::prelude::*;
use noctra_plugin_sdk::text::collapse_whitespace;
use std::collections::HashMap;

const BASE: &str = "https://asurascans.com";
const CHAPTER_IMAGE_MARKER: &str = "/asura-images/chapters/";

pub struct AsuraScans;

impl Source for AsuraScans {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "asurascans".into(),
            name: "Asura Scans".into(),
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
        self.browse(&format!("{BASE}/browse?page={page}&sort=rating"), page)
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        self.browse(&format!("{BASE}/browse?page={page}"), page)
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        let q = encode_query(query);
        self.browse(&format!("{BASE}/browse?page={page}&search={q}"), page)
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        let doc = http::get(absolute_url(BASE, key)).header("Referer", BASE).html()?;
        parse_details(&doc, key)
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        let res = http::get(absolute_url(BASE, key)).header("Referer", BASE).send()?;
        parse_chapters(res.text(), key, noctra_plugin_sdk::now())
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        let res = http::get(absolute_url(BASE, chapter_key)).header("Referer", BASE).send()?;
        let pages = parse_pages(res.text());
        if pages.is_empty() {
            return Err(PluginError::parse("no page images found on chapter page"));
        }
        Ok(pages)
    }
}

impl AsuraScans {
    fn browse(&self, url: &str, page: u32) -> Result<MangaPage> {
        let res = http::get(url).header("Referer", BASE).send()?;
        parse_listing(res.text(), page)
    }
}

export_source!(AsuraScans);

pub fn parse_listing(body: &str, page: u32) -> Result<MangaPage> {
    let doc = Html::parse_document(body);
    let mut items = Vec::new();
    for card in doc.select_all("div.series-card")? {
        let Some(link) = card.select_first(r#"a[href^="/comics/"]"#)? else { continue };
        let Some(key) = link.attr("href") else { continue };
        let img = card.select_first("img")?;
        let title = card
            .select_first("h3")?
            .map(|h| h.text_trimmed())
            .filter(|t| !t.is_empty())
            .or_else(|| img.and_then(|i| i.attr("alt")).map(collapse_whitespace))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        items.push(MangaEntry {
            key: key.to_owned(),
            title,
            cover_url: img.and_then(|i| i.attr("src")).map(|s| absolute_url(BASE, s)),
        });
    }
    Ok(MangaPage { has_next: links_to_page(body, page + 1), items })
}

/// True if the markup links to `page=<n>`. Checked on the raw text because the
/// pagination sits after deeply nested inline SVG, where HTML parsers do not
/// always expose it as ordinary anchors.
fn links_to_page(body: &str, n: u32) -> bool {
    let needle = format!("page={n}");
    body.match_indices(&needle).any(|(i, _)| {
        let next = body[i + needle.len()..].chars().next();
        !next.is_some_and(|c| c.is_ascii_digit())
    })
}

pub fn parse_details(doc: &Html, key: &str) -> Result<MangaDetails> {
    let title = doc
        .text_of("h1")?
        .or_else(|| doc.meta("og:title").map(|t| strip_site_suffix(&t)))
        .ok_or_else(|| PluginError::parse("series title not found"))?;

    let cover_url = doc
        .select_all(r#"img[src*="/covers/"]"#)?
        .into_iter()
        .find(|img| img.attr("alt").is_some_and(|alt| collapse_whitespace(alt) == title))
        .and_then(|img| img.attr("src").map(|s| absolute_url(BASE, s)))
        .or_else(|| doc.meta("og:image"));

    let link_texts = |css: &str| -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for a in doc.select_all(css)? {
            let text = a.text_trimmed();
            if !text.is_empty() && !out.contains(&text) {
                out.push(text);
            }
        }
        Ok(out)
    };

    let status = doc
        .select_all("span, div, p")?
        .into_iter()
        .filter(|e| e.children().count() == 1)
        .map(|e| PublishStatus::parse(&e.text_trimmed()))
        .find(|s| *s != PublishStatus::Unknown)
        .unwrap_or_default();

    Ok(MangaDetails {
        key: key.to_owned(),
        title,
        cover_url,
        url: Some(absolute_url(BASE, key)),
        description: doc.meta("og:description").or_else(|| doc.meta("description")),
        authors: link_texts(r#"a[href*="/browse?author="]"#)?,
        artists: link_texts(r#"a[href*="/browse?artist="]"#)?,
        genres: link_texts(r#"a[href*="/browse?genres="]"#)?,
        status,
    })
}

pub fn parse_chapters(body: &str, key: &str, now: i64) -> Result<Vec<ChapterEntry>> {
    let doc = Html::parse_document(body);
    let mut set = ChapterSet::new(key);

    // Pass 1: anchors in the DOM, which carry titles and dates.
    for a in doc.select_all(r#"a[href*="/chapter/"]"#)? {
        let Some(href) = a.attr("href") else { continue };
        let Some(entry) = set.add(href.strip_prefix(BASE).unwrap_or(href)) else { continue };
        for piece in a.text().map(str::trim).filter(|t| !t.is_empty()) {
            if piece.to_ascii_lowercase().starts_with("chapter") {
                entry.title.get_or_insert_with(|| collapse_whitespace(piece));
            } else if entry.uploaded_at.is_none() {
                entry.uploaded_at = parse_relative_date(piece, now);
            }
        }
    }

    // Pass 2: every chapter href in the raw markup, in case some anchors sit
    // where the parser does not expose them (see `links_to_page`).
    let needle = format!("href=\"{}", set.prefix);
    for (i, _) in body.match_indices(&needle) {
        let start = i + "href=\"".len();
        if let Some(len) = body[start..].find('"') {
            set.add(&body[start..start + len]);
        }
    }

    Ok(set.into_newest_first())
}

/// Chapters keyed by path, in first-seen order.
struct ChapterSet {
    prefix: String,
    order: Vec<String>,
    by_path: HashMap<String, ChapterEntry>,
}

impl ChapterSet {
    fn new(series_key: &str) -> Self {
        Self {
            prefix: format!("{}/chapter/", series_key.trim_end_matches('/')),
            order: Vec::new(),
            by_path: HashMap::new(),
        }
    }

    /// Adds `path` if it is a chapter of this series; returns the entry to enrich.
    fn add(&mut self, path: &str) -> Option<&mut ChapterEntry> {
        if !path.starts_with(&self.prefix) || path.len() == self.prefix.len() {
            return None;
        }
        if !self.by_path.contains_key(path) {
            self.order.push(path.to_owned());
            let entry = ChapterEntry {
                key: path.to_owned(),
                number: parse_chapter_number(path),
                url: Some(absolute_url(BASE, path)),
                ..Default::default()
            };
            self.by_path.insert(path.to_owned(), entry);
        }
        self.by_path.get_mut(path)
    }

    fn into_newest_first(mut self) -> Vec<ChapterEntry> {
        let mut chapters: Vec<ChapterEntry> = self.order.iter().filter_map(|k| self.by_path.remove(k)).collect();
        chapters.sort_by(|a, b| b.number.partial_cmp(&a.number).unwrap_or(std::cmp::Ordering::Equal));
        chapters
    }
}

/// Collects chapter image URLs from the raw page, whether they sit in `<img>`
/// tags or in an embedded JSON payload. Only the directory with the most
/// images is kept, which drops thumbnails and banners.
pub fn parse_pages(body: &str) -> Vec<PageEntry> {
    let text = body.replace("\\/", "/").replace("&amp;", "&");
    let mut urls: Vec<String> = Vec::new();
    let mut from = 0;
    while let Some(found) = text[from..].find(CHAPTER_IMAGE_MARKER) {
        let at = from + found;
        from = at + CHAPTER_IMAGE_MARKER.len();
        let Some(start) = text[..at].rfind("https://") else { continue };
        if text[start..at].contains(|c: char| is_url_end(c)) {
            continue;
        }
        let end = text[at..].find(is_url_end).map_or(text.len(), |i| at + i);
        let url = &text[start..end];
        let lower = url.to_ascii_lowercase();
        let is_image = [".webp", ".jpg", ".jpeg", ".png", ".avif", ".gif"]
            .iter()
            .any(|ext| lower.split('?').next().is_some_and(|p| p.ends_with(ext)));
        if is_image && !urls.iter().any(|u| u == url) {
            urls.push(url.to_owned());
        }
    }

    let dir_of = |u: &str| u.split('?').next().unwrap_or(u).rsplit_once('/').map(|(d, _)| d.to_owned());
    let mut counts: HashMap<String, usize> = HashMap::new();
    for u in &urls {
        if let Some(d) = dir_of(u) {
            *counts.entry(d).or_default() += 1;
        }
    }
    let Some(best) = counts.into_iter().max_by_key(|(_, n)| *n).map(|(d, _)| d) else {
        return Vec::new();
    };

    urls.into_iter()
        .filter(|u| dir_of(u).as_deref() == Some(best.as_str()))
        .enumerate()
        .map(|(i, url)| PageEntry { index: i as u32, url, headers: vec![("Referer".into(), format!("{BASE}/"))] })
        .collect()
}

fn is_url_end(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | '\\' | ',' | ']')
}

fn strip_site_suffix(title: &str) -> String {
    title.split(" | ").next().unwrap_or(title).trim().to_owned()
}

fn encode_query(q: &str) -> String {
    let mut out = String::with_capacity(q.len());
    for b in q.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &str = r#"<div id="series-grid">
      <div class="series-card group" data-series-id="2127">
        <a href="/comics/absolute-regression-a2cee785" class="block"><img src="https://cdn.asurascans.com/asura-images/covers/absolute-regression.5742b2-400.webp" alt="Absolute Regression"/></a>
        <div class="p-3"><a href="/comics/absolute-regression-a2cee785"><h3 class="text-sm">Absolute Regression</h3></a></div>
      </div>
      <div class="series-card group" data-series-id="6147">
        <a href="/comics/my-avatars-path-a2cee785"><img src="https://cdn.asurascans.com/asura-images/covers/x.webp" alt="My Avatars&#x27; Path"/></a>
      </div>
    </div>
    <a href="/browse?page=2">2</a><a href="/browse?page=3">3</a>"#;

    const SERIES: &str = r#"<html><head><meta property="og:description" content="A former pastor lives in another world."></head><body>
      <img src="https://cdn.asurascans.com/asura-images/covers/pastor.e338a2-400.webp" alt="The Former Pastor">
      <h1>The Former Pastor</h1>
      <span>ongoing</span><span>manhwa</span>
      <a href="/browse?author=MammothXM">MammothXM</a>
      <a href="/browse?artist=Blue%20Line%20Studio">Blue Line Studio</a>
      <a href="/browse?genres=action">Action</a><a href="/browse?genres=fantasy">Fantasy</a>
      <a href="/comics/pastor-a2cee785/chapter/1">First Chapter</a>
      <a href="/comics/pastor-a2cee785/chapter/2"><span>Chapter 2 - Loyalty</span><span>2 days ago</span></a>
      <a href="/comics/pastor-a2cee785/chapter/1"><span>Chapter 1</span><span>last week</span></a>
      <a href="/comics/other-a2cee785/chapter/9">Other series</a>
    </body></html>"#;

    #[test]
    fn listing() {
        let page = parse_listing(LISTING, 1).unwrap();
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].key, "/comics/absolute-regression-a2cee785");
        assert_eq!(page.items[0].title, "Absolute Regression");
        assert_eq!(page.items[1].title, "My Avatars' Path", "falls back to the cover alt text");
        assert!(page.has_next);
        assert!(!parse_listing(LISTING, 3).unwrap().has_next);
        assert!(!links_to_page(r#"<a href="/browse?page=20">"#, 2), "page=20 is not page=2");
        assert!(links_to_page(r#"<a href="/browse?sort=rating&amp;page=2">"#, 2));
    }

    #[test]
    fn details() {
        let d = parse_details(&Html::parse_document(SERIES), "/comics/pastor-a2cee785").unwrap();
        assert_eq!(d.title, "The Former Pastor");
        assert_eq!(d.status, PublishStatus::Ongoing);
        assert_eq!(d.authors, ["MammothXM"]);
        assert_eq!(d.artists, ["Blue Line Studio"]);
        assert_eq!(d.genres, ["Action", "Fantasy"]);
        assert!(d.cover_url.unwrap().ends_with("pastor.e338a2-400.webp"));
        assert_eq!(d.description.as_deref(), Some("A former pastor lives in another world."));
    }

    #[test]
    fn chapters() {
        let now = 10_000_000;
        let ch = parse_chapters(SERIES, "/comics/pastor-a2cee785", now).unwrap();
        assert_eq!(ch.len(), 2, "deduplicated, other series excluded");
        assert_eq!(ch[0].number, Some(2.0));
        assert_eq!(ch[0].title.as_deref(), Some("Chapter 2 - Loyalty"));
        assert_eq!(ch[0].uploaded_at, Some(now - 2 * 86_400));
        assert_eq!(ch[1].title.as_deref(), Some("Chapter 1"), "upgraded from the 'First Chapter' link");
        assert_eq!(ch[1].uploaded_at, Some(now - 7 * 86_400));
    }

    #[test]
    fn chapters_found_in_raw_markup() {
        // Anchor inside SVG foreign content: not an HTML <a> to the parser.
        let body = r#"<svg><a href="/comics/x-1/chapter/3">Chapter 3</a></svg>"#;
        let ch = parse_chapters(body, "/comics/x-1", 0).unwrap();
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].number, Some(3.0));
    }

    #[test]
    fn pages_from_img_tags_and_json() {
        let html = r#"<img src="https://cdn.asurascans.com/asura-images/covers/c.webp">
          <img src="https://cdn.asurascans.com/asura-images/chapters/pastor/8/a1.webp?v=1" alt="Page 1">
          <img src="https://cdn.asurascans.com/asura-images/chapters/pastor/8/b2.webp?v=1" alt="Page 2">
          <script>self.__next_f.push([1,"{\"url\":\"https:\/\/cdn.asurascans.com\/asura-images\/chapters\/pastor\/8\/c3.webp?v=1\"}"])</script>
          <img src="https://cdn.asurascans.com/asura-images/chapters/banner/x.png">"#;
        let pages = parse_pages(html);
        let urls: Vec<_> = pages.iter().map(|p| p.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://cdn.asurascans.com/asura-images/chapters/pastor/8/a1.webp?v=1",
                "https://cdn.asurascans.com/asura-images/chapters/pastor/8/b2.webp?v=1",
                "https://cdn.asurascans.com/asura-images/chapters/pastor/8/c3.webp?v=1",
            ]
        );
        assert_eq!(pages[2].index, 2);
    }

    #[test]
    fn query_encoding() {
        assert_eq!(encode_query(" solo leveling&co "), "solo+leveling%26co");
    }
}
