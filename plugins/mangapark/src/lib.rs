//! MangaPark source, through the GraphQL endpoint its own pages use (`POST /apo/`).
//!
//! * `get_searchComic` lists and searches series (English translations only).
//! * `get_comicNode` is one series, `get_comicChapterList` its chapters.
//! * `get_chapterNode` gives a chapter's image URLs.
//!
//! Series and chapter keys are MangaPark's numeric ids. The `nsfw` cookie decides
//! whether adult series are listed; this plugin asks for them hidden.

use noctra_plugin_sdk::prelude::*;
use serde_json::{Value, json};

const BASE: &str = "https://mangapark.net";
const LANG: &str = "en";
const PAGE_SIZE: u32 = 24;

const SEARCH_QUERY: &str = "query($select: SearchComic_Select) { get_searchComic(select: $select) { \
    paging { page pages } items { data { id name urlPath urlCoverOri } } } }";

const DETAILS_QUERY: &str = "query($id: ID!) { get_comicNode(id: $id) { data { \
    id name altNames authors artists genres originalStatus uploadStatus summary urlPath urlCoverOri } } }";

const CHAPTERS_QUERY: &str = "query($id: ID!) { get_comicChapterList(comicId: $id) { data { \
    id dname title dateCreate dateModify urlPath srcTitle userNode { data { name } } } } }";

const PAGES_QUERY: &str = "query($id: ID!) { get_chapterNode(id: $id) { data { imageFile { urlList } } } }";

pub struct MangaPark;

impl Source for MangaPark {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "mangapark".into(),
            name: "MangaPark".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            base_url: BASE.into(),
            lang: LANG.into(),
            nsfw: false,
            supports_latest: true,
        }
    }

    fn new() -> Self {
        Self
    }

    fn popular(&self, page: u32) -> Result<MangaPage> {
        self.filtered_search("", page, &Filters::default().with("sort", &["field_score"]))
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        self.filtered_search("", page, &Filters::default().with("sort", &["field_update"]))
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        self.filtered_search(query, page, &Filters::default())
    }

    fn filters(&self) -> Result<Vec<Filter>> {
        let opts = |pairs: &[(&str, &str)]| pairs.iter().map(|(id, name)| FilterOption::new(*id, *name)).collect();
        Ok(vec![
            Filter::Select {
                id: "sort".into(),
                name: "Sort by".into(),
                options: opts(&[
                    ("field_score", "Rating"),
                    ("field_follow", "Most follows"),
                    ("field_review", "Most reviews"),
                    ("field_comment", "Most comments"),
                    ("field_chapter", "Most chapters"),
                    ("field_update", "Latest update"),
                    ("field_create", "Recently added"),
                    ("field_name", "Name"),
                ]),
                default: None,
            },
            Filter::Multi { id: "genres".into(), name: "Genres".into(), options: opts(GENRES), can_exclude: true },
            Filter::Select {
                id: "origin".into(),
                name: "Original language".into(),
                options: opts(&[
                    ("", "Any"),
                    ("ja", "Japanese (manga)"),
                    ("ko", "Korean (manhwa)"),
                    ("zh", "Chinese (manhua)"),
                    ("en", "English"),
                ]),
                default: None,
            },
            Filter::Select {
                id: "status".into(),
                name: "Original status".into(),
                options: opts(&[
                    ("", "Any"),
                    ("pending", "Pending"),
                    ("ongoing", "Ongoing"),
                    ("completed", "Completed"),
                    ("hiatus", "Hiatus"),
                    ("cancelled", "Cancelled"),
                ]),
                default: None,
            },
        ])
    }

    fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
        parse_search(&self.graphql(SEARCH_QUERY, json!({ "select": search_select(query, page, filters) }))?, page)
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        parse_details(&self.graphql(DETAILS_QUERY, json!({ "id": key }))?)
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        parse_chapters(&self.graphql(CHAPTERS_QUERY, json!({ "id": key }))?)
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        let pages = parse_pages(&self.graphql(PAGES_QUERY, json!({ "id": chapter_key }))?);
        if pages.is_empty() {
            return Err(PluginError::parse("no page images in this chapter"));
        }
        Ok(pages)
    }
}

impl MangaPark {
    fn graphql(&self, query: &str, variables: Value) -> Result<Value> {
        let body = json!({ "query": query, "variables": variables }).to_string();
        let res: Value = http::post(format!("{BASE}/apo/"), body)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .header("Referer", format!("{BASE}/"))
            .header("Cookie", "nsfw=0; wd=1280x720")
            .header("apollo-require-preflight", "true")
            .send()?
            .json()?;
        if let Some(msg) = res["errors"][0]["message"].as_str() {
            return Err(PluginError::other(format!("MangaPark: {msg}")));
        }
        Ok(res["data"].clone())
    }
}

export_source!(MangaPark);

pub fn search_select(query: &str, page: u32, filters: &Filters) -> Value {
    let query = query.trim();
    let sort = filters.get("sort").unwrap_or("field_score");
    let mut select = json!({
        "page": page,
        "size": PAGE_SIZE,
        "incTLangs": [LANG],
        "sortby": sort,
    });
    if !query.is_empty() {
        select["word"] = json!(query);
    }
    if !filters.included("genres").is_empty() {
        select["incGenres"] = json!(filters.included("genres"));
    }
    if !filters.excluded("genres").is_empty() {
        select["excGenres"] = json!(filters.excluded("genres"));
    }
    if let Some(o) = filters.get("origin") {
        select["incOLangs"] = json!([o]);
    }
    if let Some(s) = filters.get("status") {
        select["origStatus"] = json!(s);
    }
    select
}

pub fn parse_search(data: &Value, page: u32) -> Result<MangaPage> {
    let result = &data["get_searchComic"];
    let items: Vec<MangaEntry> = result["items"]
        .as_array()
        .ok_or_else(|| PluginError::parse("search answer has no items"))?
        .iter()
        .filter_map(|i| {
            let d = &i["data"];
            Some(MangaEntry { key: id_of(&d["id"])?, title: text(&d["name"])?, cover_url: image(&d["urlCoverOri"]) })
        })
        .collect();
    let has_next = match result["paging"]["pages"].as_u64() {
        Some(pages) => (page as u64) < pages,
        None => items.len() as u32 >= PAGE_SIZE,
    };
    Ok(MangaPage { items, has_next })
}

pub fn parse_details(data: &Value) -> Result<MangaDetails> {
    let d = &data["get_comicNode"]["data"];
    let key = id_of(&d["id"]).ok_or_else(|| PluginError::parse("series not found"))?;
    let list = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(text).collect() };
    let mut description = text(&d["summary"]);
    let alt = list(&d["altNames"]);
    if !alt.is_empty() {
        let line = format!("Also known as: {}", alt.iter().take(3).cloned().collect::<Vec<_>>().join("; "));
        description = Some(match description {
            Some(s) => format!("{s}\n\n{line}"),
            None => line,
        });
    }
    let status = [&d["uploadStatus"], &d["originalStatus"]]
        .iter()
        .filter_map(|s| s.as_str())
        .map(PublishStatus::parse)
        .find(|s| *s != PublishStatus::Unknown)
        .unwrap_or_default();
    Ok(MangaDetails {
        url: d["urlPath"].as_str().map(|p| absolute_url(BASE, p)).or_else(|| Some(format!("{BASE}/title/{key}"))),
        key,
        title: text(&d["name"]).ok_or_else(|| PluginError::parse("series has no title"))?,
        cover_url: image(&d["urlCoverOri"]),
        description,
        authors: list(&d["authors"]),
        artists: list(&d["artists"]),
        genres: list(&d["genres"]).into_iter().map(|g| genre_name(&g)).collect(),
        status,
    })
}

/// Chapters, newest first (the API lists them oldest first).
pub fn parse_chapters(data: &Value) -> Result<Vec<ChapterEntry>> {
    let list = data["get_comicChapterList"].as_array().ok_or_else(|| PluginError::parse("no chapter list"))?;
    let mut out: Vec<ChapterEntry> = list
        .iter()
        .filter_map(|c| {
            let d = &c["data"];
            let key = id_of(&d["id"])?;
            let dname = text(&d["dname"]).unwrap_or_else(|| "Chapter".into());
            let mut title = match text(&d["title"]) {
                Some(t) => format!("{dname}: {t}"),
                None => dname.clone(),
            };
            if let Some(group) = text(&d["srcTitle"]).or_else(|| text(&d["userNode"]["data"]["name"])) {
                title.push_str(&format!(" ({group})"));
            }
            let millis = d["dateCreate"].as_i64().or_else(|| d["dateModify"].as_i64());
            Some(ChapterEntry {
                number: chapter_number(&dname),
                title: Some(title),
                uploaded_at: millis.map(|ms| ms / 1000),
                url: d["urlPath"].as_str().map(|p| absolute_url(BASE, p)),
                key,
            })
        })
        .collect();
    out.reverse();
    Ok(out)
}

pub fn parse_pages(data: &Value) -> Vec<PageEntry> {
    data["get_chapterNode"]["data"]["imageFile"]["urlList"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .enumerate()
        .map(|(i, url)| PageEntry {
            index: i as u32,
            url: absolute_url(BASE, url),
            headers: vec![("Referer".into(), format!("{BASE}/"))],
        })
        .collect()
}

/// "Vol.2 Ch.15.5" → 15.5, "Chapter 7" → 7.
fn chapter_number(dname: &str) -> Option<f64> {
    let lower = dname.to_ascii_lowercase();
    let at = lower.find("ch.").map(|i| i + 3).or_else(|| lower.find("chapter").map(|i| i + 7))?;
    let rest = lower[at..].trim_start();
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
    rest[..end].trim_end_matches('.').parse().ok()
}

/// Ids come back as strings or numbers.
fn id_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

fn image(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(|s| absolute_url(BASE, s))
}

/// "slice_of_life" → "Slice of life".
fn genre_name(slug: &str) -> String {
    if let Some((_, name)) = GENRES.iter().find(|(id, _)| *id == slug) {
        return (*name).to_owned();
    }
    let s = slug.replace('_', " ");
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

const GENRES: &[(&str, &str)] = &[
    ("action", "Action"),
    ("adventure", "Adventure"),
    ("comedy", "Comedy"),
    ("cooking", "Cooking"),
    ("crime", "Crime"),
    ("drama", "Drama"),
    ("fantasy", "Fantasy"),
    ("gender_bender", "Gender bender"),
    ("harem", "Harem"),
    ("historical", "Historical"),
    ("horror", "Horror"),
    ("isekai", "Isekai"),
    ("josei", "Josei"),
    ("martial_arts", "Martial arts"),
    ("mecha", "Mecha"),
    ("medical", "Medical"),
    ("music", "Music"),
    ("mystery", "Mystery"),
    ("psychological", "Psychological"),
    ("reincarnation", "Reincarnation"),
    ("romance", "Romance"),
    ("school_life", "School life"),
    ("sci_fi", "Sci-fi"),
    ("seinen", "Seinen"),
    ("shoujo", "Shoujo"),
    ("shounen", "Shounen"),
    ("slice_of_life", "Slice of life"),
    ("sports", "Sports"),
    ("supernatural", "Supernatural"),
    ("survival", "Survival"),
    ("thriller", "Thriller"),
    ("time_travel", "Time travel"),
    ("tragedy", "Tragedy"),
    ("villainess", "Villainess"),
    ("webtoon", "Webtoon"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search() {
        let data = json!({ "get_searchComic": {
            "paging": { "page": 1, "pages": 3 },
            "items": [
                { "data": { "id": "75577", "name": "Solo Leveling", "urlPath": "/title/75577-en-solo-leveling", "urlCoverOri": "/thumb/W600/a.jpg" } },
                { "data": { "id": 12, "name": " ", "urlCoverOri": null } }
            ]
        }});
        let p = parse_search(&data, 1).unwrap();
        assert_eq!(p.items.len(), 1, "untitled entry dropped");
        assert_eq!(p.items[0].key, "75577");
        assert_eq!(p.items[0].cover_url.as_deref(), Some("https://mangapark.net/thumb/W600/a.jpg"));
        assert!(p.has_next);
        assert!(!parse_search(&data, 3).unwrap().has_next);
    }

    #[test]
    fn select() {
        let mut f =
            Filters::default().with("genres", &["action"]).with("origin", &["ko"]).with("sort", &["field_update"]);
        f.0.get_mut("genres").unwrap().excluded = vec!["harem".into()];
        let s = search_select(" solo ", 2, &f);
        assert_eq!(s["word"], "solo");
        assert_eq!(s["page"], 2);
        assert_eq!(s["incTLangs"], json!(["en"]));
        assert_eq!(s["incGenres"], json!(["action"]));
        assert_eq!(s["excGenres"], json!(["harem"]));
        assert_eq!(s["incOLangs"], json!(["ko"]));
        assert_eq!(s["sortby"], "field_update");
        assert!(search_select("", 1, &Filters::default()).get("word").is_none());
    }

    #[test]
    fn details() {
        let data = json!({ "get_comicNode": { "data": {
            "id": "75577", "name": "Solo Leveling", "altNames": ["Na Honjaman Level Up"],
            "authors": ["Chugong"], "artists": ["DUBU"], "genres": ["action", "slice_of_life", "new_one"],
            "originalStatus": "completed", "uploadStatus": null, "summary": "Hunters.",
            "urlPath": "/title/75577-en-solo-leveling", "urlCoverOri": "https://x.org/c.jpg"
        }}});
        let d = parse_details(&data).unwrap();
        assert_eq!(d.key, "75577");
        assert_eq!(d.status, PublishStatus::Completed);
        assert_eq!(d.genres, ["Action", "Slice of life", "New one"]);
        assert_eq!(d.description.as_deref(), Some("Hunters.\n\nAlso known as: Na Honjaman Level Up"));
        assert_eq!(d.url.as_deref(), Some("https://mangapark.net/title/75577-en-solo-leveling"));
        assert_eq!(d.cover_url.as_deref(), Some("https://x.org/c.jpg"));
    }

    #[test]
    fn chapters() {
        let data = json!({ "get_comicChapterList": [
            { "data": { "id": "1", "dname": "Vol.1 Ch.1", "title": "Awakening", "dateCreate": 1_600_000_000_000i64, "urlPath": "/title/75577-en-solo-leveling/1-ch-1", "userNode": { "data": { "name": "uploader" } } } },
            { "data": { "id": 2, "dname": "Chapter 2.5", "title": null, "dateModify": 1_600_100_000_000i64, "srcTitle": "Team B" } }
        ]});
        let ch = parse_chapters(&data).unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].key, "2", "newest first");
        assert_eq!(ch[0].number, Some(2.5));
        assert_eq!(ch[0].title.as_deref(), Some("Chapter 2.5 (Team B)"));
        assert_eq!(ch[1].title.as_deref(), Some("Vol.1 Ch.1: Awakening (uploader)"));
        assert_eq!(ch[1].number, Some(1.0));
        assert_eq!(ch[1].uploaded_at, Some(1_600_000_000));
        assert_eq!(ch[1].url.as_deref(), Some("https://mangapark.net/title/75577-en-solo-leveling/1-ch-1"));
    }

    #[test]
    fn pages() {
        let data = json!({ "get_chapterNode": { "data": { "imageFile": { "urlList": ["https://s01.mpqom.org/media/a.jpg", "https://s01.mpqom.org/media/b.jpg"] } } } });
        let p = parse_pages(&data);
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].url, "https://s01.mpqom.org/media/b.jpg");
        assert!(parse_pages(&json!({})).is_empty());
    }

    #[test]
    fn numbers() {
        assert_eq!(chapter_number("Vol.3 Ch.21"), Some(21.0));
        assert_eq!(chapter_number("Ch. 7."), Some(7.0));
        assert_eq!(chapter_number("Oneshot"), None);
    }
}
