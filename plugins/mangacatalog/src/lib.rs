//! Manga Catalog: one reader for the Manga Catalog network, a family of sites that each
//! carry one franchise (Read Berserk, Read One Piece, Read Kingdom and others).
//!
//! This is a template plugin. The app installs a copy per site, and the site's address
//! and settings come from the host through [`noctra_plugin_sdk::site`]:
//!
//! | Option | Meaning |
//! |---|---|
//! | `series` | The site's series, as a JSON list of `[name, address]` pairs. |
//!
//! The sites have no search or listing of their own, so the popular list is `series`
//! and search filters it. Both site layouts are read: the newer one, chapters in a grid,
//! and the older one, chapters in a table.
//!
//! Series keys are paths such as `/manga/berserk/`; chapter keys are paths too.

use noctra_plugin_sdk::prelude::*;
use noctra_template_kit::{Site, clean_text, own_text};

const EXAMPLE: &str = "https://readberserk.com";

pub struct MangaCatalog {
    site: Site,
}

impl Source for MangaCatalog {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "mangacatalog".into(),
            name: "Manga Catalog".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            base_url: Site::current(EXAMPLE).base,
            lang: "en".into(),
            nsfw: false,
            supports_latest: false,
        }
    }

    fn new() -> Self {
        Self { site: Site::current(EXAMPLE) }
    }

    fn popular(&self, _page: u32) -> Result<MangaPage> {
        Ok(MangaPage { items: series(&self.site), has_next: false })
    }

    fn search(&self, query: &str, _page: u32) -> Result<MangaPage> {
        Ok(MangaPage { items: search(series(&self.site), query), has_next: false })
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        let name = series(&self.site).into_iter().find(|s| s.key == key).map(|s| s.title);
        parse_details(&self.site, &self.get(&self.site.url(key))?, key, name)
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        Ok(parse_chapters(&self.site, &self.get(&self.site.url(key))?, noctra_plugin_sdk::now()))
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

export_source!(MangaCatalog);

impl MangaCatalog {
    fn get(&self, url: &str) -> Result<String> {
        Ok(http::get(url).header("Referer", format!("{}/", self.site.base)).send()?.text().to_owned())
    }
}

/// The site's series from the `series` option, sorted by name.
pub fn series(site: &Site) -> Vec<MangaEntry> {
    let pairs: Vec<(String, String)> =
        site.option("series").and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
    let mut out: Vec<MangaEntry> = Vec::new();
    for (name, url) in pairs {
        let key = site.key(&site.url(&url));
        if !name.trim().is_empty() && !out.iter().any(|o| o.key == key) {
            out.push(MangaEntry { key, title: name.trim().to_owned(), cover_url: None });
        }
    }
    out.sort_by_key(|s| s.title.to_lowercase());
    out
}

/// Series whose name or address matches `query` (romanised titles are only in addresses).
pub fn search(series: Vec<MangaEntry>, query: &str) -> Vec<MangaEntry> {
    let q = query.trim().to_lowercase();
    let slug = q.replace(' ', "-");
    series.into_iter().filter(|s| s.title.to_lowercase().contains(&q) || s.key.to_lowercase().contains(&slug)).collect()
}

pub fn parse_details(site: &Site, body: &str, key: &str, name: Option<String>) -> Result<MangaDetails> {
    let doc = Html::parse_document(body);
    let title = doc
        .select_first("div.container > h1, h2 > span")?
        .and_then(clean_text)
        .map(|t| t.trim_start_matches("Manga:").trim().to_owned())
        .or(name)
        .or_else(|| doc.meta("og:title"))
        .ok_or_else(|| PluginError::parse("series title not found"))?;
    let description = match doc.select_first("div.bg-bg-secondary > div.px-6 > div.flex-col")? {
        Some(info) => {
            let text = info.text_trimmed();
            Some(text.split_once("Description").map_or(text.as_str(), |(_, d)| d).trim().to_owned())
        }
        None => {
            let paragraphs: Vec<String> =
                doc.select_all("div.card-body > p")?.into_iter().filter_map(clean_text).collect();
            Some(paragraphs.join("\n\n"))
        }
    }
    .filter(|d| !d.is_empty())
    .or_else(|| doc.meta("og:description"));
    let cover = doc
        .select_first("div.flex > img, .card-img-right")?
        .and_then(|img| img.attr("src"))
        .map(|src| site.url(src.trim()))
        .or_else(|| doc.meta("og:image"));
    Ok(MangaDetails {
        key: key.to_owned(),
        title,
        cover_url: cover,
        url: Some(site.url(key)),
        description,
        authors: Vec::new(),
        artists: Vec::new(),
        genres: Vec::new(),
        status: PublishStatus::Unknown,
    })
}

pub fn parse_chapters(site: &Site, body: &str, now: i64) -> Vec<ChapterEntry> {
    let doc = Html::parse_document(body);
    let mut out: Vec<ChapterEntry> = Vec::new();
    let push = |out: &mut Vec<ChapterEntry>, href: &str, title: String, date: Option<i64>| {
        let key = site.key(&site.url(href.trim()));
        if href.trim().is_empty() || out.iter().any(|c| c.key == key) {
            return;
        }
        out.push(ChapterEntry {
            url: Some(site.url(&key)),
            number: parse_chapter_number(&title),
            title: Some(title).filter(|t| !t.is_empty()),
            uploaded_at: date,
            key,
        });
    };
    // Newer layout: one grid row per chapter, its link in a `col-span-4` cell and an
    // optional subtitle in small print.
    for cell in doc.select_all("div.w-full div.grid div.col-span-4").unwrap_or_default() {
        let Some(link) = cell.select_first("a").ok().flatten() else { continue };
        let Some(href) = link.attr("href") else { continue };
        let row = cell.parent().and_then(ElementRef::wrap);
        let subtitle = cell
            .select_all(".text-xs")
            .unwrap_or_default()
            .into_iter()
            .chain(row.map(|r| r.select_all(".text-xs").unwrap_or_default()).unwrap_or_default())
            .filter(|e| e.value().name() != "a" && e.select_first("a").ok().flatten().is_none())
            .find_map(clean_text);
        let name = own_text(link);
        let title = match subtitle {
            Some(s) if s != name => format!("{name} - {s}"),
            _ => name,
        };
        push(&mut out, href, title, None);
    }
    if !out.is_empty() {
        return out;
    }
    // Older layout: a table with the chapter, its date and a "Read" button.
    for row in doc.select_all("tbody > tr").unwrap_or_default() {
        let link = row.select_first("a.btn-primary").ok().flatten().or_else(|| row.select_first("a").ok().flatten());
        let Some(href) = link.and_then(|a| a.attr("href")) else { continue };
        let name = row.select_first("td:first-child").ok().flatten().map(|t| t.text_trimmed()).unwrap_or_default();
        let date = row
            .select_first("td:nth-child(2)")
            .ok()
            .flatten()
            .and_then(|d| noctra_template_kit::parse_date(&d.text_trimmed(), now));
        push(&mut out, href, name, date);
    }
    out
}

pub fn parse_pages(site: &Site, body: &str) -> Vec<String> {
    let doc = Html::parse_document(body);
    let mut urls: Vec<String> = Vec::new();
    for img in doc.select_all("img.js-page, img.pages__img, div.pages img").unwrap_or_default() {
        // The first page is in `src`, the lazy-loaded rest in `data-src`.
        let Some(src) = ["data-src", "src"]
            .iter()
            .filter_map(|a| img.attr(a).map(str::trim))
            .find(|v| !v.is_empty() && !v.starts_with("data:"))
        else {
            continue;
        };
        let url = if src.starts_with("//") { format!("https:{src}") } else { site.url(src) };
        if !urls.contains(&url) {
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
        let series = r#"[["Berserk","https://readberserk.com/manga/berserk/"],["Duranki","https://readberserk.com/manga/duranki/"],["Colored","https://readberserk.com/manga/berserk-colored/"]]"#;
        Site::new("https://readberserk.com", BTreeMap::from([("series".to_owned(), series.to_owned())]))
    }

    #[test]
    fn lists_and_searches_series() {
        let all = series(&site());
        assert_eq!(all.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Berserk", "Colored", "Duranki"]);
        assert_eq!(all[0].key, "/manga/berserk/");
        let found = search(all.clone(), "berserk colored");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "Colored");
        assert_eq!(search(all, "dur").len(), 1);
        assert!(series(&Site::new("https://x.com", BTreeMap::new())).is_empty());
    }

    #[test]
    fn grid_layout() {
        let html = r#"<div class="container"><h1>One Piece</h1></div>
            <div class="bg-bg-secondary"><div class="px-6"><div class="flex-col">Status Ongoing Description The story of Luffy.</div></div></div>
            <div class="flex"><img src="/cover.jpg"></div>
            <div class="w-full"><div class="bg-bg-secondary"><div class="grid">
              <div class="col-span-4"><a href="https://ww13.readonepiece.com/chapter/one-piece-chapter-1130/">One Piece Chapter 1130</a></div>
              <div class="text-xs">Darkness</div></div></div>
            <div class="bg-bg-secondary"><div class="grid">
              <div class="col-span-4"><a href="/chapter/one-piece-chapter-1129/">One Piece Chapter 1129</a></div></div></div></div>"#;
        let site = Site::new("https://ww13.readonepiece.com", BTreeMap::new());
        let d = parse_details(&site, html, "/manga/one-piece/", None).unwrap();
        assert_eq!(d.title, "One Piece");
        assert_eq!(d.description.as_deref(), Some("The story of Luffy."));
        assert_eq!(d.cover_url.as_deref(), Some("https://ww13.readonepiece.com/cover.jpg"));
        let c = parse_chapters(&site, html, 0);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].key, "/chapter/one-piece-chapter-1130/");
        assert_eq!(c[0].title.as_deref(), Some("One Piece Chapter 1130 - Darkness"));
        assert_eq!(c[0].number, Some(1130.0));
        assert_eq!(c[1].title.as_deref(), Some("One Piece Chapter 1129"));
    }

    #[test]
    fn snk_grid_layout() {
        let html = r#"<div class="w-full"><div class="grid"><div class="col-span-4"><a href="/chapter/shingeki-no-kyojin-chapter-139/">Shingeki No Kyojin Chapter 139</a><div class="text-xs">Final</div></div></div></div>"#;
        let c = parse_chapters(&site(), html, 0);
        assert_eq!(c[0].title.as_deref(), Some("Shingeki No Kyojin Chapter 139 - Final"));
    }

    #[test]
    fn table_layout() {
        let html = r#"<h2><span>Berserk</span></h2><img class="card-img-right" src="https://readberserk.com/c.jpg">
            <div class="card-body"><p>Guts, the Black Swordsman.</p></div>
            <table><tbody><tr><td>Berserk Chapter 380</td><td>Sep 5, 2025</td><td><a class="btn btn-primary" href="https://readberserk.com/chapter/berserk-chapter-380/">Read</a></td></tr></tbody></table>"#;
        let d = parse_details(&site(), html, "/manga/berserk/", Some("Berserk".into())).unwrap();
        assert_eq!(d.title, "Berserk");
        assert_eq!(d.description.as_deref(), Some("Guts, the Black Swordsman."));
        let c = parse_chapters(&site(), html, 1_800_000_000);
        assert_eq!(c[0].key, "/chapter/berserk-chapter-380/");
        assert_eq!(c[0].number, Some(380.0));
        assert_eq!(c[0].uploaded_at, Some(1_757_030_400));
    }

    #[test]
    fn pages() {
        let html = r#"<img class="js-page" src="https://cdn.example.com/1.jpg"><img class="js-page" src="data:image/gif;base64,x" data-src="https://cdn.example.com/2.jpg">
            <div class="pages"><img class="pages__img" src="https://cdn.example.com/1.jpg"></div>"#;
        assert_eq!(parse_pages(&site(), html), ["https://cdn.example.com/1.jpg", "https://cdn.example.com/2.jpg"]);
    }
}
