//! Asura Scans source.
//!
//! Site layout (December 2026):
//! * `/browse?page=N[&search=Q]` lists `div.series-card` items.
//! * `/comics/<slug>-<id>` is a series page with chapter links
//!   `/comics/<slug>-<id>/chapter/<n>`.
//!   The site replaces every `<id>` from time to time. Old addresses redirect, but
//!   the page then links to chapters under the new `<id>`, so series are compared
//!   without it (see `same_series`) and chapter keys keep the `<id>` of the series
//!   key, which is what the app has saved reading progress under.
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
        parse_details(&fetch_series(key)?.html(), key)
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        parse_chapters(fetch_series(key)?.text(), key, noctra_plugin_sdk::now())
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        let first = fetch(chapter_key).map(|res| parse_pages(res.text()));
        match &first {
            Ok(pages) if !pages.is_empty() => return first,
            Ok(_) | Err(PluginError::Http { status: Some(_), .. }) => {}
            Err(_) => return first,
        }
        // The address may be out of date: look up the chapter's current one.
        if let Some(path) = current_chapter_path(chapter_key)?.filter(|path| path != chapter_key) {
            let pages = parse_pages(fetch(&path)?.text());
            if !pages.is_empty() {
                return Ok(pages);
            }
        }
        first.and(Err(PluginError::parse("no page images found on chapter page")))
    }
}

impl AsuraScans {
    fn browse(&self, url: &str, page: u32) -> Result<MangaPage> {
        let res = http::get(url).header("Referer", BASE).send()?;
        parse_listing(res.text(), page)
    }
}

export_source!(AsuraScans);

fn fetch(path: &str) -> Result<http::Response> {
    http::get(absolute_url(BASE, path)).header("Referer", BASE).send()
}

/// Loads a series page. If its address is out of date and no longer redirects,
/// the address without the `<id>` leads to the current one.
fn fetch_series(key: &str) -> Result<http::Response> {
    match fetch(key) {
        Err(PluginError::Http { status: Some(_), .. }) if without_id(key) != key => fetch(without_id(key)),
        res => res,
    }
}

/// Where the site has a chapter now, read from its series page.
fn current_chapter_path(chapter_key: &str) -> Result<Option<String>> {
    let Some((series, _)) = chapter_key.split_once("/chapter/") else { return Ok(None) };
    let chapters = parse_chapters(fetch_series(series)?.text(), series, 0)?;
    let url = chapters.into_iter().find(|c| c.key == chapter_key).and_then(|c| c.url);
    Ok(url.map(|u| u.strip_prefix(BASE).unwrap_or(&u).to_owned()))
}

/// `/comics/pastor-a2cee785` without the `-a2cee785` the site changes over time.
fn without_id(series: &str) -> &str {
    let series = series.trim_end_matches('/');
    match series.rsplit_once('-') {
        Some((name, id)) if id.len() == 8 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) => name,
        _ => series,
    }
}

/// True if two series paths differ at most in their `<id>`.
fn same_series(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim_end_matches('/'), b.trim_end_matches('/'));
    a == b || without_id(a) == without_id(b) || without_id(a) == b || a == without_id(b)
}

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

    // Pass 1: anchors in the DOM, which carry titles and dates. A chapter row is
    //   <a href=".../chapter/320"><span>Chapter <!-- -->320</span>
    //     <span>Demon King of Salvation (2)</span><span>21 hours ago</span></a>
    // Other links to a chapter ("First Chapter" buttons) have no "Chapter …" label.
    for a in doc.select_all(r#"a[href*="/chapter/"]"#)? {
        let Some(href) = a.attr("href") else { continue };
        let Some(entry) = set.add(href) else { continue };
        let row = ChapterRow::read(a, now)?;
        if entry.title.is_none() {
            entry.title = row.title();
        }
        if entry.uploaded_at.is_none() {
            entry.uploaded_at = row.date;
        }
    }

    // Pass 2: every chapter href in the raw markup, in case some anchors sit
    // where the parser does not expose them (see `links_to_page`).
    for (i, start) in body.match_indices("href=\"") {
        let href = &body[i + start.len()..];
        if let Some(len) = href.find('"') {
            set.add(&href[..len]);
        }
    }

    Ok(set.into_newest_first())
}

/// The labels inside one chapter link.
#[derive(Default)]
struct ChapterRow {
    /// "Chapter 320"
    name: Option<String>,
    /// "Demon King of Salvation (2)"
    subtitle: Option<String>,
    date: Option<i64>,
}

impl ChapterRow {
    fn read(a: ElementRef<'_>, now: i64) -> Result<Self> {
        // Each <span> joined into one string: React splits "Chapter <!-- -->320"
        // into separate text nodes. Links without spans are read as one label.
        let mut labels: Vec<String> =
            a.select_all("span")?.iter().map(|s| collapse_whitespace(&s.text().collect::<String>())).collect();
        if labels.is_empty() {
            labels = a.text().map(collapse_whitespace).collect();
        }
        let mut row = Self::default();
        for label in labels.into_iter().filter(|l| !l.is_empty()) {
            if row.date.is_none()
                && let Some(date) = parse_relative_date(&label, now).or_else(|| parse_month_day_year(&label))
            {
                row.date = Some(date);
            } else if row.name.is_none() && label.to_ascii_lowercase().starts_with("chapter") {
                row.name = Some(label);
            } else if row.name.is_some() && row.subtitle.is_none() {
                row.subtitle = Some(label);
            }
        }
        Ok(row)
    }

    /// "Chapter 320: Demon King of Salvation (2)", or None for links that are
    /// not chapter rows.
    fn title(&self) -> Option<String> {
        let name = self.name.as_ref()?;
        Some(match &self.subtitle {
            Some(sub) if !name.contains(sub.as_str()) => format!("{name}: {sub}"),
            _ => name.clone(),
        })
    }
}

/// Parses dates like "Dec 21, 2022" or "December 21, 2022" (midnight UTC).
fn parse_month_day_year(label: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let cleaned = label.replace(',', " ");
    let mut words = cleaned.split_whitespace();
    let month_word = words.next()?.to_ascii_lowercase();
    let month = MONTHS.iter().position(|m| month_word.starts_with(m))? as i64 + 1;
    let day: i64 = words.next()?.trim_end_matches(|c: char| c.is_ascii_alphabetic()).parse().ok()?;
    let year: i64 = words.next()?.parse().ok()?;
    if words.next().is_some() || !(1..=31).contains(&day) || !(1970..=9999).contains(&year) {
        return None;
    }
    // Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400)
}

/// Chapters of one series by key, in first-seen order.
struct ChapterSet {
    series_key: String,
    order: Vec<String>,
    by_key: HashMap<String, ChapterEntry>,
}

impl ChapterSet {
    fn new(series_key: &str) -> Self {
        Self { series_key: series_key.trim_end_matches('/').to_owned(), order: Vec::new(), by_key: HashMap::new() }
    }

    /// Adds the chapter `href` points to if it is one of this series; returns the
    /// entry to enrich. Query strings and fragments (`#resume`) are not part of the key.
    fn add(&mut self, href: &str) -> Option<&mut ChapterEntry> {
        let path = href.strip_prefix(BASE).unwrap_or(href);
        let path = path.split(['#', '?']).next().unwrap_or(path);
        let (series, chapter) = path.split_once("/chapter/")?;
        if chapter.is_empty() || !same_series(series, &self.series_key) {
            return None;
        }
        let key = format!("{}/chapter/{chapter}", self.series_key);
        if !self.by_key.contains_key(&key) {
            self.order.push(key.clone());
            let entry = ChapterEntry {
                key: key.clone(),
                number: parse_chapter_number(path),
                url: Some(absolute_url(BASE, path)),
                ..Default::default()
            };
            self.by_key.insert(key.clone(), entry);
        }
        self.by_key.get_mut(&key)
    }

    fn into_newest_first(mut self) -> Vec<ChapterEntry> {
        let mut chapters: Vec<ChapterEntry> = self.order.iter().filter_map(|k| self.by_key.remove(k)).collect();
        chapters.sort_by(|a, b| b.number.partial_cmp(&a.number).unwrap_or(std::cmp::Ordering::Equal));
        chapters
    }
}

/// Collects chapter image URLs from the raw page, whether they sit in `<img>`
/// tags or in an embedded JSON payload. Only the directory with the most
/// images is kept, which drops thumbnails and banners.
pub fn parse_pages(body: &str) -> Vec<PageEntry> {
    // Page lists also appear JSON-encoded inside HTML attributes (Astro island
    // props), where quotes are `&quot;`: decode so URLs end where they should.
    let text = body.replace("\\/", "/").replace("&quot;", "\"").replace("&#34;", "\"").replace("&amp;", "&");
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
    fn chapters_from_live_markup() {
        // Copied from asurascans.com (December 2026).
        let body = r#"
          <a href="https://asurascans.com/comics/orv-a2cee785/chapter/0#resume"><span>First Chapter</span></a>
          <a href="/comics/orv-a2cee785/chapter/320" data-astro-prefetch="hover"><div><div><div><span class="font-medium">Chapter <!-- -->320</span></div><span class="block truncate">Demon King of Salvation (2)</span></div></div><div><span class="text-sm">21 hours ago</span></div></a>
          <a href="/comics/orv-a2cee785/chapter/0" data-astro-prefetch="hover"><div><div><div><span class="font-medium">Chapter <!-- -->0</span></div><span class="block truncate">Prologue</span></div></div><div><span class="text-sm">Dec 21, 2022</span></div></a>"#;
        let now = 1_800_000_000;
        let ch = parse_chapters(body, "/comics/orv-a2cee785", now).unwrap();
        assert_eq!(ch.len(), 2, "the #resume link is chapter 0, not a third chapter");
        assert_eq!(ch[0].title.as_deref(), Some("Chapter 320: Demon King of Salvation (2)"));
        assert_eq!(ch[0].number, Some(320.0));
        assert_eq!(ch[0].uploaded_at, Some(now - 21 * 3600));
        assert_eq!(ch[1].title.as_deref(), Some("Chapter 0: Prologue"));
        assert_eq!(ch[1].key, "/comics/orv-a2cee785/chapter/0");
        assert_eq!(ch[1].uploaded_at, Some(1_671_580_800), "2022-12-21T00:00:00Z");
    }

    #[test]
    fn chapters_after_the_site_changed_its_ids() {
        // The saved key has the old id; the page the site redirects to has the new one.
        let ch = parse_chapters(SERIES, "/comics/pastor-0f1e2d3c", 0).unwrap();
        assert_eq!(ch.len(), 2, "other series still excluded");
        assert_eq!(ch[0].key, "/comics/pastor-0f1e2d3c/chapter/2", "keys stay the same, so progress is kept");
        assert_eq!(ch[0].url.as_deref(), Some("https://asurascans.com/comics/pastor-a2cee785/chapter/2"));
        assert_eq!(parse_chapters(SERIES, "/comics/pastor", 0).unwrap().len(), 2, "a key without an id");
    }

    #[test]
    fn series_ids() {
        assert_eq!(without_id("/comics/pastor-a2cee785"), "/comics/pastor");
        assert_eq!(without_id("/comics/the-former-pastor"), "/comics/the-former-pastor");
        assert!(same_series("/comics/solo-leveling-a2cee785", "/comics/solo-leveling"));
        assert!(!same_series("/comics/pastor-2-a2cee785", "/comics/pastor-a2cee785"));
    }

    #[test]
    fn month_day_year_dates() {
        assert_eq!(parse_month_day_year("Jan 1, 1970"), Some(0));
        assert_eq!(parse_month_day_year("February 29, 2024"), Some(1_709_164_800));
        assert_eq!(parse_month_day_year("Chapter 5"), None);
        assert_eq!(parse_month_day_year("Dec 21, 2022 extra"), None);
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
          <img src="https://cdn.asurascans.com/asura-images/chapters/banner/x.png">
          <astro-island props="{&quot;pages&quot;:[1,[[0,{&quot;url&quot;:[0,&quot;https://cdn.asurascans.com/asura-images/chapters/pastor/8/c3.webp?v=1&quot;],&quot;width&quot;:[0,900]}]]]}"></astro-island>"#;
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
