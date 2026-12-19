//! MangaDex source, through the public API at api.mangadex.org.
//!
//! * `GET /manga?…&includes[]=cover_art` lists and searches series (20 a page; the
//!   API refuses `offset + limit` past 10,000).
//! * `GET /manga/{id}?includes[]=…` is a series with its cover, authors and artists.
//! * `GET /manga/{id}/feed?translatedLanguage[]=en` lists its chapters, 500 at a time.
//! * `GET /at-home/server/{chapter}` names an image server for one chapter.
//!
//! Series and chapter keys are MangaDex ids (UUIDs). Chapters hosted on another site
//! (MANGA Plus and others) have no pages on MangaDex and are left out.

use noctra_plugin_sdk::prelude::*;
use serde_json::Value;

const API: &str = "https://api.mangadex.org";
const SITE: &str = "https://mangadex.org";
const COVERS: &str = "https://uploads.mangadex.org/covers";
const LANG: &str = "en";
const PAGE_SIZE: u32 = 20;
const FEED_SIZE: u32 = 500;
/// The API answers 400 when `offset + limit` passes this.
const MAX_RESULTS: u32 = 10_000;

const DEFAULT_RATINGS: [&str; 2] = ["safe", "suggestive"];

pub struct MangaDex;

impl Source for MangaDex {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "mangadex".into(),
            name: "MangaDex".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            base_url: SITE.into(),
            lang: LANG.into(),
            nsfw: false,
            supports_latest: true,
        }
    }

    fn new() -> Self {
        Self
    }

    fn popular(&self, page: u32) -> Result<MangaPage> {
        self.listing(&search_url("", page, &Filters::default().with("sort", &["followedCount"])), page)
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        self.listing(&search_url("", page, &Filters::default().with("sort", &["latestUploadedChapter"])), page)
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        self.filtered_search(query, page, &Filters::default())
    }

    fn filters(&self) -> Result<Vec<Filter>> {
        let mut filters = static_filters();
        // Tags come from the API so new ones appear without an update. Without them
        // the other filters still work.
        if let Ok(body) = http::get(format!("{API}/manga/tag")).send().and_then(|r| r.json::<Value>()) {
            let tags = parse_tags(&body);
            if !tags.is_empty() {
                filters.push(Filter::Multi {
                    id: "tags".into(),
                    name: "Tags".into(),
                    options: tags,
                    can_exclude: true,
                });
            }
        }
        Ok(filters)
    }

    fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
        // A pasted MangaDex link or id opens that series.
        if page == 1
            && let Some(id) = series_id_in(query)
        {
            let body: Value = http::get(details_url(&id)).send()?.json()?;
            let d = parse_details(&body)?;
            return Ok(MangaPage {
                items: vec![MangaEntry { key: d.key, title: d.title, cover_url: d.cover_url }],
                has_next: false,
            });
        }
        self.listing(&search_url(query, page, filters), page)
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        let body: Value = http::get(details_url(key)).send()?.json()?;
        parse_details(&body)
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        let mut chapters = Vec::new();
        let mut offset = 0;
        loop {
            let body: Value = http::get(feed_url(key, offset)).send()?.json()?;
            let (mut batch, total) = parse_feed(&body)?;
            let got = body["data"].as_array().map_or(0, Vec::len) as u32;
            chapters.append(&mut batch);
            offset += FEED_SIZE;
            if got == 0 || offset >= total {
                break;
            }
        }
        Ok(chapters)
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        let body: Value = http::get(format!("{API}/at-home/server/{chapter_key}")).send()?.json()?;
        let pages = parse_pages(&body);
        if pages.is_empty() {
            return Err(PluginError::parse("this chapter has no pages on MangaDex"));
        }
        Ok(pages)
    }
}

impl MangaDex {
    fn listing(&self, url: &str, page: u32) -> Result<MangaPage> {
        let body: Value = http::get(url).send()?.json()?;
        parse_listing(&body, page)
    }
}

export_source!(MangaDex);

fn static_filters() -> Vec<Filter> {
    let opts = |pairs: &[(&str, &str)]| pairs.iter().map(|(id, name)| FilterOption::new(*id, *name)).collect();
    vec![
        Filter::Select {
            id: "sort".into(),
            name: "Sort by".into(),
            options: opts(&[
                ("relevance", "Best match"),
                ("followedCount", "Most followed"),
                ("latestUploadedChapter", "Latest upload"),
                ("rating", "Highest rated"),
                ("createdAt", "Recently added"),
                ("title", "Title"),
                ("year", "Year"),
            ]),
            default: None,
        },
        Filter::Multi {
            id: "status".into(),
            name: "Status".into(),
            options: opts(&[
                ("ongoing", "Ongoing"),
                ("completed", "Completed"),
                ("hiatus", "Hiatus"),
                ("cancelled", "Cancelled"),
            ]),
            can_exclude: false,
        },
        Filter::Multi {
            id: "demographic".into(),
            name: "Demographic".into(),
            options: opts(&[
                ("shounen", "Shounen"),
                ("shoujo", "Shoujo"),
                ("seinen", "Seinen"),
                ("josei", "Josei"),
                ("none", "None"),
            ]),
            can_exclude: false,
        },
        Filter::Multi {
            id: "origin".into(),
            name: "Original language".into(),
            options: opts(&[
                ("ja", "Japanese (manga)"),
                ("ko", "Korean (manhwa)"),
                ("zh", "Chinese (manhua)"),
                ("en", "English"),
            ]),
            can_exclude: false,
        },
        Filter::Multi {
            id: "rating".into(),
            name: "Content rating".into(),
            options: opts(&[("safe", "Safe"), ("suggestive", "Suggestive")]),
            can_exclude: false,
        },
    ]
}

/// The tag list from `GET /manga/tag`, by name.
pub fn parse_tags(body: &Value) -> Vec<FilterOption> {
    let mut tags: Vec<FilterOption> = body["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| Some(FilterOption::new(t["id"].as_str()?, localized(&t["attributes"]["name"])?)))
        .collect();
    tags.sort_by(|a, b| a.name.cmp(&b.name));
    tags
}

pub fn search_url(query: &str, page: u32, filters: &Filters) -> String {
    let offset = page.saturating_sub(1) * PAGE_SIZE;
    let mut url = format!(
        "{API}/manga?limit={PAGE_SIZE}&offset={offset}&includes[]=cover_art&availableTranslatedLanguage[]={LANG}&hasAvailableChapters=true"
    );
    let query = query.trim();
    if !query.is_empty() {
        url.push_str(&format!("&title={}", encode(query)));
    }
    let sort = filters.get("sort").unwrap_or(if query.is_empty() { "followedCount" } else { "relevance" });
    let direction = if sort == "title" { "asc" } else { "desc" };
    if sort != "relevance" || !query.is_empty() {
        url.push_str(&format!("&order[{sort}]={direction}"));
    }
    let ratings: Vec<&str> = match filters.included("rating") {
        [] => DEFAULT_RATINGS.to_vec(),
        chosen => chosen.iter().map(String::as_str).filter(|r| DEFAULT_RATINGS.contains(r)).collect(),
    };
    for r in ratings {
        url.push_str(&format!("&contentRating[]={r}"));
    }
    for (filter, param) in
        [("status", "status"), ("demographic", "publicationDemographic"), ("origin", "originalLanguage")]
    {
        for v in filters.included(filter) {
            url.push_str(&format!("&{param}[]={}", encode(v)));
        }
    }
    for t in filters.included("tags") {
        url.push_str(&format!("&includedTags[]={}", encode(t)));
    }
    for t in filters.excluded("tags") {
        url.push_str(&format!("&excludedTags[]={}", encode(t)));
    }
    url
}

fn details_url(id: &str) -> String {
    format!("{API}/manga/{id}?includes[]=cover_art&includes[]=author&includes[]=artist")
}

fn feed_url(id: &str, offset: u32) -> String {
    format!(
        "{API}/manga/{id}/feed?limit={FEED_SIZE}&offset={offset}&translatedLanguage[]={LANG}&includes[]=scanlation_group\
         &order[volume]=desc&order[chapter]=desc&includeExternalUrl=0&includeEmptyPages=0\
         &contentRating[]=safe&contentRating[]=suggestive&contentRating[]=erotica&contentRating[]=pornographic"
    )
}

pub fn parse_listing(body: &Value, page: u32) -> Result<MangaPage> {
    let data = body["data"].as_array().ok_or_else(|| api_error(body))?;
    let items = data.iter().filter_map(entry).collect();
    let total = body["total"].as_u64().unwrap_or(0) as u32;
    let next_offset = page * PAGE_SIZE;
    Ok(MangaPage { items, has_next: next_offset < total && next_offset + PAGE_SIZE <= MAX_RESULTS })
}

fn entry(manga: &Value) -> Option<MangaEntry> {
    let id = manga["id"].as_str()?;
    Some(MangaEntry { key: id.to_owned(), title: title(&manga["attributes"])?, cover_url: cover(manga, ".512.jpg") })
}

pub fn parse_details(body: &Value) -> Result<MangaDetails> {
    let manga = &body["data"];
    let id = manga["id"].as_str().ok_or_else(|| api_error(body))?;
    let attrs = &manga["attributes"];
    let names = |kind: &str| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for r in relationships(manga, kind) {
            if let Some(n) = r["attributes"]["name"].as_str()
                && !out.iter().any(|o| o == n)
            {
                out.push(n.to_owned());
            }
        }
        out
    };
    let mut genres: Vec<String> = Vec::new();
    if let Some(d) = attrs["publicationDemographic"].as_str() {
        genres.push(capitalize(d));
    }
    for tag in attrs["tags"].as_array().into_iter().flatten() {
        if let Some(name) = localized(&tag["attributes"]["name"]) {
            genres.push(name);
        }
    }
    let mut description = localized(&attrs["description"]).map(|d| clean_markdown(&d)).filter(|d| !d.is_empty());
    let alt: Vec<String> = attrs["altTitles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t.get("en").or_else(|| t.get("ja-ro")).and_then(Value::as_str).map(str::to_owned))
        .take(3)
        .collect();
    if !alt.is_empty() {
        let line = format!("Also known as: {}", alt.join("; "));
        description = Some(match description {
            Some(d) => format!("{d}\n\n{line}"),
            None => line,
        });
    }
    Ok(MangaDetails {
        key: id.to_owned(),
        title: title(attrs).ok_or_else(|| PluginError::parse("series has no title"))?,
        cover_url: cover(manga, ""),
        url: Some(format!("{SITE}/title/{id}")),
        description,
        authors: names("author"),
        artists: names("artist"),
        genres,
        status: attrs["status"].as_str().map(PublishStatus::parse).unwrap_or_default(),
    })
}

/// One page of a series feed, and the feed's total.
pub fn parse_feed(body: &Value) -> Result<(Vec<ChapterEntry>, u32)> {
    let data = body["data"].as_array().ok_or_else(|| api_error(body))?;
    let chapters = data
        .iter()
        .filter_map(|ch| {
            let id = ch["id"].as_str()?;
            let a = &ch["attributes"];
            // External chapters (MANGA Plus and others) can't be read here.
            if a["externalUrl"].as_str().is_some_and(|u| !u.is_empty()) || a["pages"].as_u64() == Some(0) {
                return None;
            }
            let groups: Vec<&str> =
                relationships(ch, "scanlation_group").filter_map(|g| g["attributes"]["name"].as_str()).collect();
            Some(ChapterEntry {
                key: id.to_owned(),
                title: Some(chapter_title(a, &groups)),
                number: a["chapter"].as_str().and_then(|n| n.trim().parse().ok()),
                uploaded_at: a["publishAt"].as_str().or_else(|| a["readableAt"].as_str()).and_then(parse_iso_date),
                url: Some(format!("{SITE}/chapter/{id}")),
            })
        })
        .collect();
    Ok((chapters, body["total"].as_u64().unwrap_or(0) as u32))
}

/// "Vol. 3 Ch. 21: The Return (Group)"; "Oneshot" when there is no number.
fn chapter_title(a: &Value, groups: &[&str]) -> String {
    let mut out = String::new();
    if let Some(v) = a["volume"].as_str().filter(|v| !v.is_empty()) {
        out.push_str(&format!("Vol. {v} "));
    }
    match a["chapter"].as_str().filter(|c| !c.is_empty()) {
        Some(c) => out.push_str(&format!("Ch. {c}")),
        None if out.is_empty() => out.push_str("Oneshot"),
        None => out.truncate(out.trim_end().len()),
    }
    if let Some(t) = a["title"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
        out.push_str(&format!(": {t}"));
    }
    if !groups.is_empty() {
        out.push_str(&format!(" ({})", groups.join(", ")));
    }
    out
}

pub fn parse_pages(body: &Value) -> Vec<PageEntry> {
    let (Some(base), Some(hash)) = (body["baseUrl"].as_str(), body["chapter"]["hash"].as_str()) else {
        return Vec::new();
    };
    body["chapter"]["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .enumerate()
        .map(|(i, file)| PageEntry { index: i as u32, url: format!("{base}/data/{hash}/{file}"), headers: Vec::new() })
        .collect()
}

fn relationships<'a>(item: &'a Value, kind: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
    item["relationships"].as_array().into_iter().flatten().filter(move |r| r["type"] == kind)
}

fn cover(manga: &Value, size: &str) -> Option<String> {
    let id = manga["id"].as_str()?;
    let file = relationships(manga, "cover_art").find_map(|r| r["attributes"]["fileName"].as_str())?;
    Some(format!("{COVERS}/{id}/{file}{size}"))
}

/// The English title, else the romanized one, else any.
fn title(attrs: &Value) -> Option<String> {
    localized(&attrs["title"]).or_else(|| {
        attrs["altTitles"].as_array()?.iter().find_map(|t| t.get(LANG).and_then(Value::as_str).map(str::to_owned))
    })
}

/// A `{ "en": "…", "ja": "…" }` map read in the order English, romanized, any.
fn localized(map: &Value) -> Option<String> {
    let obj = map.as_object()?;
    ["en", "ja-ro", "ko-ro", "zh-ro"]
        .iter()
        .find_map(|k| obj.get(*k))
        .or_else(|| obj.values().next())
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// Descriptions are Markdown: keep the text, drop link targets and the trailing
/// "---" block of links most series carry.
fn clean_markdown(text: &str) -> String {
    let text = text.split("\n---").next().unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        let after = &rest[start + 1..];
        match after.find("](").and_then(|mid| after[mid..].find(')').map(|end| (mid, mid + end))) {
            Some((mid, end)) if !after[..mid].contains(['[', ']']) => {
                out.push_str(&rest[..start]);
                out.push_str(&after[..mid]);
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str(&rest[..=start]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace("__", "").trim().to_owned()
}

/// A series id from a MangaDex link or a bare id.
pub fn series_id_in(query: &str) -> Option<String> {
    let q = query.trim();
    let candidate = match q.find("mangadex.org/title/") {
        Some(i) => q[i + "mangadex.org/title/".len()..].split(['/', '?', '#']).next()?,
        None => q,
    };
    is_uuid(candidate).then(|| candidate.to_ascii_lowercase())
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == '-' } else { c.is_ascii_hexdigit() })
}

fn api_error(body: &Value) -> PluginError {
    let detail = body["errors"][0]["detail"].as_str().or_else(|| body["errors"][0]["title"].as_str());
    PluginError::other(format!("MangaDex: {}", detail.unwrap_or("unexpected answer")))
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// "2021-05-25T22:53:07+00:00" to Unix seconds.
pub fn parse_iso_date(s: &str) -> Option<i64> {
    let num = |r: std::ops::Range<usize>| -> Option<i64> { s.get(r)?.parse().ok() };
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, m, sec) = (num(11..13).unwrap_or(0), num(14..16).unwrap_or(0), num(17..19).unwrap_or(0));
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Offset such as "+09:00" after the seconds (and any fraction).
    let tail = s.get(19..).unwrap_or("");
    let tail = tail.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match tail.as_bytes().first() {
        Some(b'+' | b'-') if tail.len() >= 6 => {
            let mins = tail[1..3].parse::<i64>().ok()? * 60 + tail[4..6].parse::<i64>().ok()?;
            if tail.starts_with('-') { -mins } else { mins }
        }
        _ => 0,
    };
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + h * 3600 + m * 60 + sec - offset * 60)
}

fn encode(q: &str) -> String {
    let mut out = String::with_capacity(q.len());
    for b in q.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "a96676e5-8ae2-425e-b549-7f15dd34a6d8";

    fn manga() -> Value {
        json!({
            "id": ID, "type": "manga",
            "attributes": {
                "title": { "en": "Komi Can't Communicate" },
                "altTitles": [{ "ja": "古見さんは、コミュ症です。" }, { "ja-ro": "Komi-san wa, Komyushou desu." }],
                "description": { "en": "Komi is **shy**. See [the wiki](https://x.y).\n\n---\n**Links:**\n- [Official](https://z)", "ja": "…" },
                "status": "completed",
                "publicationDemographic": "shounen",
                "tags": [{ "id": "t1", "attributes": { "name": { "en": "Comedy" } } }]
            },
            "relationships": [
                { "id": "c1", "type": "cover_art", "attributes": { "fileName": "cover.jpg" } },
                { "id": "p1", "type": "author", "attributes": { "name": "Oda Tomohito" } },
                { "id": "p1", "type": "artist", "attributes": { "name": "Oda Tomohito" } }
            ]
        })
    }

    #[test]
    fn listing() {
        let body = json!({ "result": "ok", "data": [manga()], "limit": 20, "offset": 0, "total": 45 });
        let page = parse_listing(&body, 1).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].key, ID);
        assert_eq!(page.items[0].title, "Komi Can't Communicate");
        assert_eq!(page.items[0].cover_url.as_deref(), Some(&*format!("{COVERS}/{ID}/cover.jpg.512.jpg")));
        assert!(page.has_next);
        assert!(!parse_listing(&body, 3).unwrap().has_next, "60 > 45");
        let deep = json!({ "data": [], "total": 50_000 });
        assert!(!parse_listing(&deep, 500).unwrap().has_next, "API stops at 10,000");
        let err = json!({ "result": "error", "errors": [{ "detail": "bad offset" }] });
        assert_eq!(parse_listing(&err, 1).unwrap_err().to_string(), "MangaDex: bad offset");
    }

    #[test]
    fn details() {
        let d = parse_details(&json!({ "data": manga() })).unwrap();
        assert_eq!(d.title, "Komi Can't Communicate");
        assert_eq!(d.status, PublishStatus::Completed);
        assert_eq!(d.authors, ["Oda Tomohito"]);
        assert_eq!(d.artists, ["Oda Tomohito"]);
        assert_eq!(d.genres, ["Shounen", "Comedy"]);
        assert_eq!(d.url.as_deref(), Some(&*format!("{SITE}/title/{ID}")));
        assert_eq!(
            d.description.as_deref(),
            Some("Komi is shy. See the wiki.\n\nAlso known as: Komi-san wa, Komyushou desu.")
        );
    }

    #[test]
    fn feed() {
        let body = json!({ "data": [
            { "id": "c3", "attributes": { "volume": "2", "chapter": "10.5", "title": "Extra", "publishAt": "2021-05-25T22:53:07+00:00", "pages": 12 },
              "relationships": [{ "type": "scanlation_group", "attributes": { "name": "Team A" } }, { "type": "user" }] },
            { "id": "c2", "attributes": { "volume": null, "chapter": "9", "title": null, "externalUrl": "https://mangaplus.shueisha.co.jp/viewer/1", "pages": 0 } },
            { "id": "c1", "attributes": { "volume": null, "chapter": null, "title": "", "publishAt": "2020-01-01T09:00:00+09:00", "pages": 30 } }
        ], "total": 3 });
        let (ch, total) = parse_feed(&body).unwrap();
        assert_eq!(total, 3);
        assert_eq!(ch.len(), 2, "external chapter dropped");
        assert_eq!(ch[0].title.as_deref(), Some("Vol. 2 Ch. 10.5: Extra (Team A)"));
        assert_eq!(ch[0].number, Some(10.5));
        assert_eq!(ch[0].uploaded_at, Some(1_621_983_187));
        assert_eq!(ch[0].url.as_deref(), Some("https://mangadex.org/chapter/c3"));
        assert_eq!(ch[1].title.as_deref(), Some("Oneshot"));
        assert_eq!(ch[1].number, None);
        assert_eq!(ch[1].uploaded_at, Some(1_577_836_800), "offset applied");
    }

    #[test]
    fn pages() {
        let body = json!({ "result": "ok", "baseUrl": "https://s1.mangadex.network",
            "chapter": { "hash": "abc", "data": ["1.png", "2.png"], "dataSaver": ["1.jpg"] } });
        let p = parse_pages(&body);
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].url, "https://s1.mangadex.network/data/abc/2.png");
        assert_eq!(p[1].index, 1);
    }

    #[test]
    fn urls() {
        let popular = search_url("", 2, &Filters::default());
        assert!(popular.contains("offset=20"));
        assert!(popular.contains("order[followedCount]=desc"));
        assert!(popular.contains("contentRating[]=safe&contentRating[]=suggestive"));
        let s =
            search_url(" one piece ", 1, &Filters::default().with("status", &["ongoing"]).with("rating", &["safe"]));
        assert!(s.contains("&title=one%20piece"));
        assert!(s.contains("order[relevance]=desc"));
        assert!(s.contains("&status[]=ongoing"));
        assert!(s.contains("contentRating[]=safe") && !s.contains("suggestive"));
        let mut tagged = Filters::default().with("tags", &["t1"]);
        tagged.0.get_mut("tags").unwrap().excluded = vec!["t2".into()];
        let t = search_url("", 1, &tagged);
        assert!(t.contains("&includedTags[]=t1") && t.contains("&excludedTags[]=t2"));
        assert!(search_url("", 1, &Filters::default().with("sort", &["title"])).contains("order[title]=asc"));
    }

    #[test]
    fn links_and_ids() {
        assert_eq!(series_id_in(&format!("https://mangadex.org/title/{ID}/komi-san")).as_deref(), Some(ID));
        assert_eq!(series_id_in(ID).as_deref(), Some(ID));
        assert_eq!(series_id_in("komi"), None);
    }

    #[test]
    fn tags() {
        let body = json!({ "data": [
            { "id": "b", "attributes": { "name": { "en": "Romance" } } },
            { "id": "a", "attributes": { "name": { "en": "Action" } } }
        ]});
        let t = parse_tags(&body);
        assert_eq!(t[0], FilterOption::new("a", "Action"));
        assert_eq!(t.len(), 2);
    }
}
