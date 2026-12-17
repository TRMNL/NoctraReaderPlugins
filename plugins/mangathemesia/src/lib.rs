//! MangaThemesia: one reader for every site built on the MangaThemesia WordPress
//! theme (formerly WPMangaStream and WPMangaReader).
//!
//! This is a template plugin. The app installs a copy per site, and the site's address
//! and settings come from the host through [`noctra_plugin_sdk::site`]. The settings are
//! the ones Keiyoushi's MangaThemesia extensions use (see `tools/keiyoushi_sites.py`):
//!
//! | Option | Meaning |
//! |---|---|
//! | `manga_path` | The series directory, `manga` by default (`komik`, `series`...). |
//! | `*_selector` | A site's own CSS selector for one part of a page. |
//!
//! Search filters follow Keiyoushi's: status, type, sort order, genres (which can be
//! excluded), author and year. The genres come from the site's series directory.
//!
//! Series and chapter keys are paths on the site, like `/manga/solo-leveling/`.

use noctra_plugin_sdk::prelude::*;
use noctra_template_kit::{
    Site, base64_decode, clean_text, encode, image_url, json_string_array_after, labelled, multi_filter, parse_date,
    parse_status, select_filter, texts,
};

const EXAMPLE: &str = "https://example.com";

/// Rows holding a label and a value, in the theme's detail layouts.
const INFO_ROWS: &str = ".infotable tr, .tsinfo .imptdt, .fmed, .spe span, .imptdt";
const STATUS_LABELS: &[&str] =
    &["status", "statut", "durum", "estado", "stato", "الحالة", "حالة العمل", "สถานะ", "連載状況", "statüsü"];
const AUTHOR_LABELS: &[&str] =
    &["author", "auteur", "autor", "المؤلف", "mangaka", "seniman", "pengarang", "yazar", "ผู้แต่ง", "นักเขียน"];
const ARTIST_LABELS: &[&str] = &["artist", "artiste", "artista", "الرسام", "illüstratör", "çizer", "sanatçı", "นักวาด"];

pub struct MangaThemesia {
    site: Site,
}

impl Source for MangaThemesia {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "mangathemesia".into(),
            name: "MangaThemesia".into(),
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
        self.list(&format!("page={page}&order=popular"))
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        self.list(&format!("page={page}&order=update"))
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        self.list(&format!("title={}&page={page}", encode(query.trim())))
    }

    fn filters(&self) -> Result<Vec<Filter>> {
        let genres = self.get(&self.dir_url()).map(|body| parse_genres(&body)).unwrap_or_default();
        Ok(filter_list(genres))
    }

    fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
        self.list(&search_query(query, page, filters))
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        parse_details(&self.site, &self.get(&self.site.url(key))?, key)
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        parse_chapters(&self.site, &self.get(&self.site.url(key))?, noctra_plugin_sdk::now())
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        parse_pages(&self.site, &self.get(&self.site.url(chapter_key))?)
    }
}

export_source!(MangaThemesia);

impl MangaThemesia {
    fn get(&self, url: &str) -> Result<String> {
        Ok(http::get(url).header("Referer", format!("{}/", self.site.base)).send()?.text().to_owned())
    }

    fn dir_url(&self) -> String {
        let dir = self.site.option("manga_path").unwrap_or("manga").trim_matches('/');
        format!("{}/{dir}/", self.site.base)
    }

    fn list(&self, query: &str) -> Result<MangaPage> {
        let body = self.get(&format!("{}?{query}", self.dir_url()))?;
        parse_list(&self.site, &body)
    }
}

// ---- filters ----------------------------------------------------------------------

pub fn filter_list(genres: Vec<FilterOption>) -> Vec<Filter> {
    let mut out = vec![
        select_filter(
            "sort",
            "Sort by",
            &[
                ("", "Default"),
                ("popular", "Popular"),
                ("update", "Latest update"),
                ("latest", "Latest added"),
                ("title", "A-Z"),
                ("titlereverse", "Z-A"),
            ],
            Some(""),
        ),
        select_filter(
            "status",
            "Status",
            &[
                ("", "All"),
                ("ongoing", "Ongoing"),
                ("completed", "Completed"),
                ("hiatus", "Hiatus"),
                ("dropped", "Dropped"),
            ],
            Some(""),
        ),
        select_filter(
            "type",
            "Type",
            &[("", "All"), ("Manga", "Manga"), ("Manhwa", "Manhwa"), ("Manhua", "Manhua"), ("Comic", "Comic")],
            Some(""),
        ),
    ];
    if !genres.is_empty() {
        out.push(multi_filter("genre", "Genres", genres, true));
    }
    out.push(Filter::Text { id: "author".into(), name: "Author".into() });
    out.push(Filter::Text { id: "year".into(), name: "Year".into() });
    out
}

/// The genre checkboxes of the series directory's filter form.
pub fn parse_genres(body: &str) -> Vec<FilterOption> {
    let doc = Html::parse_document(body);
    let mut out: Vec<FilterOption> = Vec::new();
    for li in doc.select_all("ul.genrez li").unwrap_or_default() {
        let value = li.select_first("input[type=checkbox]").ok().flatten().and_then(|i| i.attr("value"));
        let name = li.select_first("label").ok().flatten().and_then(clean_text);
        if let (Some(value), Some(name)) = (value.map(str::trim).filter(|v| !v.is_empty()), name)
            && !out.iter().any(|o| o.id == value)
        {
            out.push(FilterOption::new(value, name));
        }
    }
    out
}

/// The series directory query for a search with filters.
pub fn search_query(query: &str, page: u32, filters: &Filters) -> String {
    let mut params = Vec::new();
    if !query.trim().is_empty() {
        params.push(format!("title={}", encode(query.trim())));
    }
    params.push(format!("page={page}"));
    for (id, key) in
        [("status", "status"), ("type", "type"), ("sort", "order"), ("author", "author"), ("year", "yearx")]
    {
        if let Some(value) = filters.get(id) {
            params.push(format!("{key}={}", encode(value.trim())));
        }
    }
    for genre in filters.included("genre") {
        params.push(format!("genre%5B%5D={}", encode(genre)));
    }
    for genre in filters.excluded("genre") {
        params.push(format!("genre%5B%5D=-{}", encode(genre)));
    }
    params.join("&")
}

// ---- parsing (plain functions of the page, tested below) -------------------------

pub fn parse_list(site: &Site, body: &str) -> Result<MangaPage> {
    let doc = Html::parse_document(body);
    let cards = site.selector("list_selector", ".utao .uta .imgu, .listupd .bs .bsx, .listo .bs .bsx");
    let mut items: Vec<MangaEntry> = Vec::new();
    for card in doc.select_all(&cards)? {
        let Some(link) = card.select_first("a")? else { continue };
        let Some(href) = link.attr("href").map(str::trim).filter(|h| !h.is_empty()) else { continue };
        let key = site.key(href);
        if items.iter().any(|i| i.key == key) {
            continue;
        }
        let title = link
            .attr("title")
            .map(noctra_plugin_sdk::text::collapse_whitespace)
            .filter(|t| !t.is_empty())
            .or_else(|| card.select_first(".tt, .ntitle").ok().flatten().and_then(clean_text))
            .or_else(|| card.select_first("img").ok().flatten().and_then(|i| i.attr("alt").map(str::to_owned)))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let cover = card.select_first("img")?.and_then(|img| image_url(site, img));
        items.push(MangaEntry { key, title, cover_url: cover });
    }
    let next = site.selector("next_page_selector", "div.pagination .next, div.hpage .r");
    let has_next = doc.select_first(&next)?.is_some();
    Ok(MangaPage { items, has_next })
}

pub fn parse_details(site: &Site, body: &str, key: &str) -> Result<MangaDetails> {
    let doc = Html::parse_document(body);
    let details_css = site.selector("details_selector", "div.bigcontent, div.animefull, div.main-info, div.postbody");
    let scope = doc.select_first(&details_css)?.unwrap_or_else(|| doc.root_element());
    let title = scope
        .select_first(&site.selector("title_selector", ".entry-title, .ts-breadcrumb li:last-child span"))?
        .and_then(clean_text)
        .or_else(|| doc.meta("og:title"))
        .ok_or_else(|| PluginError::parse("series title not found"))?;
    let description = scope
        .select_first(&site.selector("description_selector", ".desc, .entry-content[itemprop=description]"))?
        .and_then(|el| {
            let paragraphs: Vec<String> =
                el.select_all("p").unwrap_or_default().into_iter().filter_map(clean_text).collect();
            if paragraphs.is_empty() { clean_text(el) } else { Some(paragraphs.join("\n\n")) }
        })
        .or_else(|| doc.meta("og:description"));
    let cover = scope
        .select_first(&site.selector("thumbnail_selector", ".infomanga > div[itemprop=image] img, .thumb img"))?
        .and_then(|img| image_url(site, img))
        .or_else(|| doc.meta("og:image"));
    let mut genres = texts(scope, &site.selector("genre_selector", "div.gnr a, .mgen a, .seriestugenre a"));
    if let Some(kind) = labelled(scope, INFO_ROWS, &["type", "tipe", "türü", "النوع", "ประเภท"])
        && !genres.iter().any(|g| g.eq_ignore_ascii_case(&kind))
    {
        genres.push(kind);
    }
    let status = match site.option("status_selector").filter(|c| selector(c).is_ok()) {
        Some(css) => scope.select_first(css)?.map(|e| parse_status(&e.text_trimmed())),
        None => None,
    }
    .filter(|s| *s != PublishStatus::Unknown)
    .or_else(|| labelled(scope, INFO_ROWS, STATUS_LABELS).map(|v| parse_status(&v)))
    .unwrap_or_default();
    let people = |key: &str, labels: &[&str]| -> Vec<String> {
        if let Some(css) = site.option(key).filter(|c| selector(c).is_ok()) {
            let found = texts(scope, css);
            if !found.is_empty() {
                return found;
            }
        }
        labelled(scope, INFO_ROWS, labels)
            .map(|v| v.split(',').map(|p| p.trim().to_owned()).filter(|p| !p.is_empty() && p != "-").collect())
            .unwrap_or_default()
    };
    Ok(MangaDetails {
        key: key.to_owned(),
        title,
        cover_url: cover,
        url: Some(site.url(key)),
        description,
        authors: people("author_selector", AUTHOR_LABELS),
        artists: people("artist_selector", ARTIST_LABELS),
        genres,
        status,
    })
}

pub fn parse_chapters(site: &Site, body: &str, now: i64) -> Result<Vec<ChapterEntry>> {
    let doc = Html::parse_document(body);
    let rows = site.selector("chapter_selector", "div.bxcl li, div.cl li, #chapterlist li");
    let mut out: Vec<ChapterEntry> = Vec::new();
    for row in doc.select_all(&rows)? {
        let Some(link) = row.select_first("a")? else { continue };
        let Some(href) = link.attr("href").map(str::trim).filter(|h| !h.is_empty() && !h.starts_with('#')) else {
            continue;
        };
        let key = site.key(href);
        if out.iter().any(|c| c.key == key) {
            continue;
        }
        let title = row
            .select_first(".lch a, .chapternum")?
            .and_then(clean_text)
            .or_else(|| clean_text(link))
            .filter(|t| !t.is_empty());
        let number = title.as_deref().and_then(parse_chapter_number).or_else(|| parse_chapter_number(&key));
        let uploaded_at = row.select_first(".chapterdate")?.and_then(clean_text).and_then(|d| parse_date(&d, now));
        out.push(ChapterEntry { url: Some(site.url(&key)), key, title, number, uploaded_at });
    }
    Ok(out)
}

pub fn parse_pages(site: &Site, body: &str) -> Result<Vec<PageEntry>> {
    let doc = Html::parse_document(body);
    let css = site.selector("page_selector", "div#readerarea img");
    let mut urls: Vec<String> = Vec::new();
    for img in doc.select_all(&css)? {
        if let Some(url) = image_url(site, img)
            && !urls.contains(&url)
        {
            urls.push(url);
        }
    }
    // Most sites build the reader with a script: `ts_reader.run({... "images": [...]})`,
    // inline or as a base64 data URL.
    if urls.is_empty() {
        let encoded = doc
            .select_first("script[src^='data:text/javascript;base64,dHNfcmVhZGVyLnJ1bih7']")?
            .and_then(|s| s.attr("src"))
            .and_then(|src| src.split_once("base64,").map(|(_, b)| b.to_owned()))
            .and_then(|b| base64_decode(&b))
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        let script = encoded.as_deref().unwrap_or(body);
        if let Some(list) = json_string_array_after(script, &["images", "imageUrls"]) {
            urls = list.into_iter().filter(|u| !u.trim().is_empty()).map(|u| site.url(&u)).collect();
        }
    }
    if urls.is_empty() {
        return Err(PluginError::parse("no page images found"));
    }
    let referer = vec![("Referer".to_owned(), format!("{}/", site.base))];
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
    fn list() {
        let html = r#"<div class="listupd">
            <div class="bs"><div class="bsx"><a href="https://example.com/manga/solo-leveling/" title="Solo Leveling">
              <div class="limit"><img src="https://example.com/c/solo.webp" alt="Solo Leveling"></div><div class="tt">Solo Leveling</div></a></div></div>
            <div class="bs"><div class="bsx"><a href="https://example.com/manga/omniscient/"><img data-lazy-src="/c/o.webp"><div class="tt"> Omniscient </div></a></div></div>
            </div><div class="hpage"><a class="r" href="?page=2">Next</a></div>"#;
        let page = parse_list(&site(), html).unwrap();
        assert!(page.has_next);
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].key, "/manga/solo-leveling/");
        assert_eq!(page.items[0].title, "Solo Leveling");
        assert_eq!(page.items[1].title, "Omniscient");
        assert_eq!(page.items[1].cover_url.as_deref(), Some("https://example.com/c/o.webp"));
    }

    #[test]
    fn details() {
        let html = r#"<div class="bigcontent"><div class="thumb"><img src="https://example.com/c/solo.webp"></div>
            <div class="infox"><h1 class="entry-title">Solo Leveling</h1>
            <div class="wd-full"><span class="mgen"><a>Action</a><a>Fantasy</a></span></div>
            <div class="entry-content entry-content-single" itemprop="description"><p>Weakest hunter.</p></div></div>
            <div class="tsinfo"><div class="imptdt">Status <i>Completed</i></div><div class="imptdt">Type <a>Manhwa</a></div>
              <div class="imptdt">Author <i>Chugong</i></div><div class="imptdt">Artist <i>DUBU, REDICE</i></div></div></div>"#;
        let d = parse_details(&site(), html, "/manga/solo-leveling/").unwrap();
        assert_eq!(d.title, "Solo Leveling");
        assert_eq!(d.status, PublishStatus::Completed);
        assert_eq!(d.genres, ["Action", "Fantasy", "Manhwa"]);
        assert_eq!(d.authors, ["Chugong"]);
        assert_eq!(d.artists, ["DUBU", "REDICE"]);
        assert_eq!(d.description.as_deref(), Some("Weakest hunter."));
        assert_eq!(d.cover_url.as_deref(), Some("https://example.com/c/solo.webp"));
    }

    #[test]
    fn details_in_table_layout() {
        let html = r#"<div class="postbody"><h1 class="entry-title">Komik</h1>
            <table class="infotable"><tr><td>Status</td><td>Berjalan</td></tr><tr><td>Pengarang</td><td>Someone</td></tr></table></div>"#;
        let d = parse_details(&site(), html, "/komik/x/").unwrap();
        assert_eq!(d.status, PublishStatus::Ongoing);
        assert_eq!(d.authors, ["Someone"]);
    }

    #[test]
    fn chapters() {
        let html = r#"<div class="eplister" id="chapterlist"><ul>
            <li data-num="201"><div class="chbox"><div class="eph-num"><a href="https://example.com/solo-leveling-chapter-201/">
              <span class="chapternum">Chapter 201</span><span class="chapterdate">December 5, 2026</span></a></div></div></li>
            <li data-num="200"><div class="chbox"><div class="eph-num"><a href="https://example.com/solo-leveling-chapter-200/">
              <span class="chapternum">Chapter 200</span><span class="chapterdate">3 days ago</span></a></div></div></li></ul></div>"#;
        let now = 2_000_000_000;
        let ch = parse_chapters(&site(), html, now).unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].key, "/solo-leveling-chapter-201/");
        assert_eq!(ch[0].title.as_deref(), Some("Chapter 201"));
        assert_eq!(ch[0].number, Some(201.0));
        assert!(ch[0].uploaded_at.is_some());
        assert_eq!(ch[1].uploaded_at, Some(now - 3 * 86_400));
    }

    #[test]
    fn pages_from_images() {
        let html = r#"<div id="readerarea"><img src="https://cdn.example.com/1.jpg"><img data-src="/2.jpg"><img src=""></div>"#;
        let p = parse_pages(&site(), html).unwrap();
        assert_eq!(
            p.iter().map(|p| p.url.as_str()).collect::<Vec<_>>(),
            ["https://cdn.example.com/1.jpg", "https://example.com/2.jpg"]
        );
    }

    #[test]
    fn pages_from_reader_script() {
        let inline = r#"<div id="readerarea"></div><script>ts_reader.run({"prevUrl":"","sources":[{"source":"Server 1","images":["https:\/\/cdn.example.com\/1.jpg","https:\/\/cdn.example.com\/2.jpg"]}]});</script>"#;
        assert_eq!(parse_pages(&site(), inline).unwrap().len(), 2);

        // The same script as a base64 data URL.
        let script = r#"ts_reader.run({"sources":[{"images":["https://cdn.example.com/a.jpg"]}]});"#;
        let encoded = base64(script.as_bytes());
        let html =
            format!(r#"<div id="readerarea"></div><script src="data:text/javascript;base64,{encoded}"></script>"#);
        let p = parse_pages(&site(), &html).unwrap();
        assert_eq!(p[0].url, "https://cdn.example.com/a.jpg");
        assert!(parse_pages(&site(), "<div id='readerarea'></div>").is_err());
    }

    fn base64(bytes: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk.iter().enumerate().fold(0u32, |acc, (i, b)| acc | (*b as u32) << (16 - 8 * i));
            for i in 0..=chunk.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        out
    }

    #[test]
    fn filters() {
        let html = r#"<ul class="genrez"><li><input type="checkbox" value="1"><label>Action</label></li>
            <li><input type="checkbox" value="7"><label> Romance </label></li></ul>"#;
        let genres = parse_genres(html);
        assert_eq!(genres, [FilterOption::new("1", "Action"), FilterOption::new("7", "Romance")]);
        assert!(filter_list(genres).iter().any(|f| matches!(f, Filter::Multi { can_exclude: true, .. })));
        let mut chosen =
            Filters::default().with("status", &["ongoing"]).with("sort", &["popular"]).with("genre", &["1"]);
        chosen.0.get_mut("genre").unwrap().excluded = vec!["7".into()];
        assert_eq!(
            search_query("solo leveling", 2, &chosen),
            "title=solo+leveling&page=2&status=ongoing&order=popular&genre%5B%5D=1&genre%5B%5D=-7"
        );
        assert_eq!(search_query("", 1, &Filters::default()), "page=1");
    }
}
