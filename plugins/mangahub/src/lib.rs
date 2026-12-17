//! MangaHub: one reader for MangaHub and its mirror sites (MangaFox.fun, 1Manga and
//! others), which share one GraphQL API and pick their catalogue with a source code.
//!
//! This is a template plugin. The app installs a copy per site, and the site's address
//! and settings come from the host through [`noctra_plugin_sdk::site`]:
//!
//! | Option | Meaning |
//! |---|---|
//! | `source` | The site's catalogue code in the API, such as `m01`. |
//!
//! The API wants an access key, which the site hands out as the `mhub_access` cookie
//! when a chapter page is opened. Encrypted page lists (`enc:v1:...`) are decrypted with
//! the key the site publishes at `/api/chapter-crypto`.
//!
//! Series keys are `/manga/<slug>`; chapter keys are `/<slug>/chapter-<number>`.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use noctra_plugin_sdk::prelude::*;
use noctra_template_kit::{Site, base64_decode, select_filter};
use serde::Deserialize;
use serde_json::Value;
use std::cell::RefCell;

const EXAMPLE: &str = "https://mangahub.io";
const PAGE_SIZE: usize = 30;
const IMAGE_CDN: &str = "https://imgx.mghcdn.com";
const THUMB_CDN: &str = "https://thumb.mghcdn.com";

pub struct MangaHub {
    site: Site,
    key: RefCell<String>,
}

impl Source for MangaHub {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "mangahub".into(),
            name: "MangaHub".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            base_url: Site::current(EXAMPLE).base,
            lang: "en".into(),
            nsfw: false,
            supports_latest: true,
        }
    }

    fn new() -> Self {
        Self { site: Site::current(EXAMPLE), key: RefCell::new(random_key(noctra_plugin_sdk::now())) }
    }

    fn popular(&self, page: u32) -> Result<MangaPage> {
        self.list(page, "", &Filters::default().with("order", &["POPULAR"]))
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        self.list(page, "", &Filters::default().with("order", &["LATEST"]))
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        self.list(page, query, &Filters::default())
    }

    fn filters(&self) -> Result<Vec<Filter>> {
        let mut out = Vec::new();
        if let Ok(data) = self.graphql("{ genres { title, slug } }", None) {
            let mut genres: Vec<(String, String)> = data["genres"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|g| Some((g["slug"].as_str()?.to_owned(), g["title"].as_str()?.to_owned())))
                        .collect()
                })
                .unwrap_or_default();
            genres.sort_by(|a, b| a.1.cmp(&b.1));
            if !genres.is_empty() {
                let mut options = vec![FilterOption::new("all", "All")];
                options.extend(genres.into_iter().map(|(slug, title)| FilterOption::new(slug, title)));
                out.push(Filter::Select {
                    id: "genre".into(),
                    name: "Genre".into(),
                    options,
                    default: Some("all".into()),
                });
            }
        }
        out.push(select_filter(
            "order",
            "Order",
            &[
                ("POPULAR", "Popular"),
                ("LATEST", "Updates"),
                ("ALPHABET", "A-Z"),
                ("NEW", "New"),
                ("COMPLETED", "Completed"),
            ],
            Some("POPULAR"),
        ));
        out.push(select_filter(
            "hide",
            "Hide",
            &[("", "Nothing"), ("nsfw", "NSFW"), ("yaoi", "Yaoi"), ("both", "NSFW and Yaoi")],
            Some(""),
        ));
        Ok(out)
    }

    fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
        self.list(page, query, filters)
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        let data = self.manga(key)?;
        Ok(to_details(&self.site, &data, key))
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        let data = self.manga(key)?;
        Ok(to_chapters(&self.site, &data, &slug_of(key)))
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        let mut parts = chapter_key.trim_matches('/').split('/');
        let (Some(slug), Some(chapter)) = (parts.next(), parts.next()) else {
            return Err(PluginError::parse(format!("bad chapter key {chapter_key}")));
        };
        let number: f64 =
            chapter.trim_start_matches("chapter-").parse().map_err(|_| PluginError::parse("chapter number"))?;
        let query = format!(
            "{{ chapter(x: {}, slug: \"{}\", number: {number}) {{ pages, mangaID, number }} }}",
            self.source(),
            escape(slug)
        );
        let refresh = format!("{}/chapter{}", self.site.base, chapter_key);
        let data = self.graphql(&query, Some(&refresh))?;
        let pages = data["chapter"]["pages"].as_str().ok_or_else(|| PluginError::parse("no pages in the reply"))?;
        let pages = match pages.starts_with("enc:v1") {
            true => self.decrypt(pages)?,
            false => pages.to_owned(),
        };
        let urls = page_urls(&pages)?;
        let referer = vec![("Referer".to_owned(), format!("{}/", self.site.base))];
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(i, url)| PageEntry { index: i as u32, url, headers: referer.clone() })
            .collect())
    }
}

export_source!(MangaHub);

#[derive(Deserialize)]
struct GraphQlReply {
    #[serde(default)]
    data: Option<Value>,
    #[serde(default)]
    errors: Vec<GraphQlError>,
}

#[derive(Deserialize)]
struct GraphQlError {
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct CryptoKeys {
    #[serde(rename = "keyId", default)]
    key_id: Option<String>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    keys: Option<std::collections::BTreeMap<String, String>>,
}

impl MangaHub {
    fn source(&self) -> String {
        let s = self.site.option("source").unwrap_or("m01");
        s.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
    }

    fn list(&self, page: u32, query: &str, filters: &Filters) -> Result<MangaPage> {
        let order = filters.get("order").unwrap_or("POPULAR");
        let order: String = order.chars().filter(|c| c.is_ascii_alphabetic()).collect();
        let genre = filters.get("genre").unwrap_or("all");
        let hide = filters.get("hide").unwrap_or_default();
        let query = format!(
            "{{ search(x: {}, q: \"{}\", genre: \"{}\", mod: {order}, hideNSFW: {}, hideYaoi: {}, offset: {}) {{ rows {{ title, slug, image }} }} }}",
            self.source(),
            escape(query.trim()),
            escape(genre),
            matches!(hide, "nsfw" | "both"),
            matches!(hide, "yaoi" | "both"),
            page.saturating_sub(1) as usize * PAGE_SIZE
        );
        let data = self.graphql(&query, None)?;
        let rows = data["search"]["rows"].as_array().cloned().unwrap_or_default();
        let items: Vec<MangaEntry> = rows
            .iter()
            .filter_map(|r| {
                Some(MangaEntry {
                    key: format!("/manga/{}", r["slug"].as_str()?),
                    title: r["title"].as_str()?.trim().to_owned(),
                    cover_url: thumb(r["image"].as_str()),
                })
            })
            .collect();
        Ok(MangaPage { has_next: rows.len() == PAGE_SIZE, items })
    }

    fn manga(&self, key: &str) -> Result<Value> {
        let slug = slug_of(key);
        let query = format!(
            "{{ manga(x: {}, slug: \"{}\") {{ title, slug, status, image, author, artist, genres, description, alternativeTitle, chapters {{ number, title, date }} }} }}",
            self.source(),
            escape(&slug)
        );
        let refresh = format!("{}/manga/{slug}", self.site.base);
        let data = self.graphql(&query, Some(&refresh))?;
        match data.get("manga") {
            Some(m) if !m.is_null() => Ok(m.clone()),
            _ => Err(PluginError::parse("series not found")),
        }
    }

    fn post(&self, query: &str) -> Result<GraphQlReply> {
        let key = self.key.borrow().clone();
        let body = serde_json::json!({ "query": query }).to_string();
        http::post(format!("{}/graphql", self.site.base), body)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .header("Referer", format!("{}/", self.site.base))
            .header("x-mhub-access", key.clone())
            .header("Cookie", format!("mhub_access={key}"))
            .send()?
            .json()
    }

    /// Runs a query; on a key error, gets a fresh key from the site and tries again.
    fn graphql(&self, query: &str, refresh_url: Option<&str>) -> Result<Value> {
        let mut last = String::new();
        for attempt in 0..3 {
            let reply = self.post(query)?;
            if reply.errors.is_empty() {
                return reply.data.ok_or_else(|| PluginError::parse("empty reply"));
            }
            last = reply.errors.iter().map(|e| e.message.as_str()).collect::<Vec<_>>().join("; ");
            if !is_key_error(&last) {
                break;
            }
            match attempt {
                0 => {
                    if let Some(key) = self.fresh_key(refresh_url) {
                        *self.key.borrow_mut() = key;
                    }
                }
                _ => *self.key.borrow_mut() = random_key(noctra_plugin_sdk::now() + attempt),
            }
        }
        Err(PluginError::other(format!("MangaHub: {last}")))
    }

    /// The key the site sets when a chapter page is opened.
    fn fresh_key(&self, refresh_url: Option<&str>) -> Option<String> {
        let url = refresh_url.map(str::to_owned).unwrap_or_else(|| {
            format!("{}/chapter/martial-peak/chapter-{}", self.site.base, 1000 + noctra_plugin_sdk::now() % 2000)
        });
        for suffix in ["?reloadKey=1", ""] {
            let Ok(res) = http::get(format!("{url}{suffix}")).header("Referer", format!("{}/", self.site.base)).send()
            else {
                continue;
            };
            let found = res.header_values("set-cookie").find_map(|c| {
                let value = c.split(';').next()?.trim().strip_prefix("mhub_access=")?;
                Some(value.to_owned()).filter(|v| !v.is_empty())
            });
            if let Some(key) = found.filter(|k| *k != *self.key.borrow()) {
                return Some(key);
            }
        }
        None
    }

    fn decrypt(&self, pages: &str) -> Result<String> {
        let keys: CryptoKeys = http::get(format!("{}/api/chapter-crypto", self.site.base))
            .header("Accept", "application/json")
            .header("Referer", format!("{}/", self.site.base))
            .json()?;
        decrypt_pages(pages, &keys)
    }
}

fn is_key_error(message: &str) -> bool {
    let m = message.to_lowercase();
    m.contains("rate") && m.contains("limit")
        || m.contains("api key")
        || m.contains("apikey")
        || m.contains("encryption")
}

/// A 32-character hex key, varied by `seed`. The site accepts any key until it is
/// rate limited, then hands out its own.
pub fn random_key(seed: i64) -> String {
    let mut x = (seed as u64) ^ 0x9E37_79B9_7F4A_7C15;
    let mut out = String::with_capacity(32);
    for _ in 0..2 {
        // splitmix64
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        out.push_str(&format!("{z:016x}"));
    }
    out
}

/// Escapes a string for a GraphQL string literal.
fn escape(s: &str) -> String {
    let json = serde_json::to_string(s).unwrap_or_default();
    json[1..json.len().saturating_sub(1).max(1)].to_owned()
}

fn slug_of(key: &str) -> String {
    key.trim_matches('/').trim_start_matches("manga/").split('/').next().unwrap_or_default().to_owned()
}

fn thumb(image: Option<&str>) -> Option<String> {
    let image = image?.trim();
    if image.is_empty() {
        return None;
    }
    Some(if image.starts_with("http") {
        image.to_owned()
    } else {
        format!("{THUMB_CDN}/{}", image.trim_start_matches('/'))
    })
}

pub fn to_details(site: &Site, m: &Value, key: &str) -> MangaDetails {
    let s = |name: &str| m[name].as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
    let mut description = s("description").unwrap_or_default();
    let alt: Vec<String> = s("alternativeTitle")
        .map(|a| a.split(';').map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned).collect())
        .unwrap_or_default();
    if !alt.is_empty() {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str("Alternative names:\n");
        description.push_str(&alt.iter().map(|t| format!("- {t}")).collect::<Vec<_>>().join("\n"));
    }
    MangaDetails {
        key: key.to_owned(),
        title: s("title").unwrap_or_default(),
        cover_url: thumb(m["image"].as_str()),
        url: Some(site.url(key)),
        description: Some(description).filter(|d| !d.is_empty()),
        authors: s("author").into_iter().collect(),
        artists: s("artist").into_iter().collect(),
        genres: s("genres")
            .map(|g| g.split(',').map(str::trim).filter(|g| !g.is_empty()).map(str::to_owned).collect())
            .unwrap_or_default(),
        status: match s("status").as_deref() {
            Some("ongoing") => PublishStatus::Ongoing,
            Some("completed") => PublishStatus::Completed,
            _ => PublishStatus::Unknown,
        },
    }
}

pub fn to_chapters(site: &Site, m: &Value, slug: &str) -> Vec<ChapterEntry> {
    let mut out: Vec<ChapterEntry> = m["chapters"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|c| {
                    let number = c["number"].as_f64()?;
                    let shown = format_number(number);
                    let title =
                        c["title"].as_str().map(noctra_plugin_sdk::text::collapse_whitespace).unwrap_or_default();
                    let name = if title.contains(&shown) {
                        title
                    } else if !title.is_empty() {
                        format!("Chapter {shown} - {title}")
                    } else {
                        format!("Chapter {shown}")
                    };
                    let key = format!("/{slug}/chapter-{shown}");
                    Some(ChapterEntry {
                        url: Some(site.url(&format!("/chapter{key}"))),
                        key,
                        title: Some(name),
                        number: Some(number),
                        uploaded_at: c["date"].as_str().and_then(iso_time),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.reverse(); // newest first
    out
}

fn format_number(n: f64) -> String {
    if n.fract() == 0.0 { format!("{}", n as i64) } else { format!("{n}") }
}

/// Seconds since 1970 for an ISO 8601 time such as `2024-05-02T10:20:30.000Z`.
fn iso_time(s: &str) -> Option<i64> {
    let s = s.trim();
    let date = noctra_template_kit::parse_date(s.get(..10)?, 0)?;
    let time = s.get(11..19).unwrap_or("00:00:00");
    let mut parts = time.split(':').map(|p| p.parse::<i64>().unwrap_or(0));
    let (h, m, sec) = (parts.next()?, parts.next()?, parts.next()?);
    Some(date + h * 3600 + m * 60 + sec)
}

/// `enc:v1:<keyId>:<iv>:<tag>:<ciphertext>`, AES-256-GCM, URL-safe base64 parts.
pub fn decrypt_pages_with(pages: &str, key_b64: &str) -> Result<String> {
    let parts: Vec<&str> = pages.split(':').collect();
    let [_, _, _, iv, tag, cipher] = parts.as_slice() else { return Err(PluginError::parse("bad encrypted pages")) };
    let bad = || PluginError::parse("bad encrypted pages");
    let key = base64_decode(key_b64).ok_or_else(bad)?;
    let iv = base64_decode(iv).ok_or_else(bad)?;
    let mut data = base64_decode(cipher).ok_or_else(bad)?;
    data.extend(base64_decode(tag).ok_or_else(bad)?);
    if iv.len() != 12 {
        return Err(bad());
    }
    let aes = Aes256Gcm::new_from_slice(&key).map_err(|_| bad())?;
    let plain = aes
        .decrypt(Nonce::from_slice(&iv), data.as_ref())
        .map_err(|_| PluginError::parse("couldn't decrypt the pages"))?;
    String::from_utf8(plain).map_err(|_| bad())
}

fn decrypt_pages(pages: &str, keys: &CryptoKeys) -> Result<String> {
    let key_id = pages.split(':').nth(2).unwrap_or_default();
    let key = keys
        .keys
        .as_ref()
        .and_then(|k| k.get(key_id))
        .or(keys.key.as_ref().filter(|_| keys.key_id.as_deref().is_none_or(|id| id == key_id)))
        .ok_or_else(|| PluginError::other(format!("no key for encrypted pages ({key_id})")))?;
    decrypt_pages_with(pages, key)
}

/// Page addresses from the reply's page list, in any of its shapes.
pub fn page_urls(pages: &str) -> Result<Vec<String>> {
    let value: Value = serde_json::from_str(pages).map_err(|e| PluginError::parse(format!("pages: {e}")))?;
    let paths: Vec<String> = match &value {
        Value::Object(o) if o.contains_key("i") => {
            let prefix = o.get("p").and_then(Value::as_str).unwrap_or_default();
            o["i"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| format!("{prefix}{s}"))).collect())
                .unwrap_or_default()
        }
        Value::Array(a) => a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        Value::Object(o) => o.values().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    };
    Ok(paths
        .into_iter()
        .map(|p| {
            if p.starts_with("http://") || p.starts_with("https://") {
                p
            } else {
                format!("{IMAGE_CDN}/{}", p.trim_start_matches('/'))
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn site() -> Site {
        Site::new("https://mangahub.io", BTreeMap::new())
    }

    #[test]
    fn keys_vary() {
        assert_eq!(random_key(1).len(), 32);
        assert_ne!(random_key(1), random_key(2));
        assert_eq!(escape("a \"b\"\n"), "a \\\"b\\\"\\n");
    }

    #[test]
    fn manga_and_chapters() {
        let m: Value = serde_json::from_str(
            r#"{"title":"Solo Leveling","status":"completed","image":"mangahub/solo.jpg","author":"Chugong","artist":"",
                "genres":"Action, Fantasy","description":"A hunter.","alternativeTitle":"Na Honjaman; 나 혼자만",
                "chapters":[{"number":1,"title":"","date":"2018-03-04T10:00:00.000Z"},{"number":1.5,"title":"Extra","date":"x"},
                            {"number":2,"title":"Chapter 2 - Return","date":"2018-03-11T00:00:00Z"}]}"#,
        )
        .unwrap();
        let d = to_details(&site(), &m, "/manga/solo-leveling");
        assert_eq!(d.status, PublishStatus::Completed);
        assert_eq!(d.cover_url.as_deref(), Some("https://thumb.mghcdn.com/mangahub/solo.jpg"));
        assert_eq!(d.genres, ["Action", "Fantasy"]);
        assert!(d.artists.is_empty());
        assert!(d.description.unwrap().ends_with("- 나 혼자만"));
        let ch = to_chapters(&site(), &m, "solo-leveling");
        assert_eq!(ch[0].key, "/solo-leveling/chapter-2");
        assert_eq!(ch[0].title.as_deref(), Some("Chapter 2 - Return"));
        assert_eq!(ch[1].title.as_deref(), Some("Chapter 1.5 - Extra"));
        assert_eq!(ch[2].uploaded_at, Some(1_520_157_600));
        assert_eq!(ch[2].url.as_deref(), Some("https://mangahub.io/chapter/solo-leveling/chapter-1"));
    }

    #[test]
    fn page_shapes() {
        assert_eq!(
            page_urls(r#"{"p":"mangahub/solo/1/","i":["1.jpg","2.jpg"]}"#).unwrap()[1],
            "https://imgx.mghcdn.com/mangahub/solo/1/2.jpg"
        );
        assert_eq!(page_urls(r#"["https://x/1.jpg"]"#).unwrap(), ["https://x/1.jpg"]);
        assert_eq!(page_urls(r#"{"1":"/a/1.jpg"}"#).unwrap(), ["https://imgx.mghcdn.com/a/1.jpg"]);
    }

    #[test]
    fn decrypts() {
        // Encrypted with AES-256-GCM, key 32 bytes of 0x01, IV 12 bytes of 0x02.
        let key = [1u8; 32];
        let iv = [2u8; 12];
        let aes = Aes256Gcm::new_from_slice(&key).unwrap();
        let sealed = aes.encrypt(Nonce::from_slice(&iv), br#"["a.jpg"]"#.as_ref()).unwrap();
        let (cipher, tag) = sealed.split_at(sealed.len() - 16);
        let b64 = |b: &[u8]| b64url(b);
        let pages = format!("enc:v1:k1:{}:{}:{}", b64(&iv), b64(tag), b64(cipher));
        assert_eq!(decrypt_pages_with(&pages, &b64(&key)).unwrap(), r#"["a.jpg"]"#);
        let keys = CryptoKeys { key_id: None, key: None, keys: Some([("k1".to_owned(), b64(&key))].into()) };
        assert_eq!(decrypt_pages(&pages, &keys).unwrap(), r#"["a.jpg"]"#);
    }

    fn b64url(bytes: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
            for i in 0..=chunk.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        out
    }
}
