# Writing a source plugin

This guide takes you from an empty folder to a published source that people can
install in Noctra. It covers how plugins run, a complete worked example with tests,
every SDK helper, the harder cases (JSON APIs, Cloudflare, images built by
JavaScript, search filters, templates), and how to publish and debug.

**Contents**

1. [Pick the right tool](#1-pick-the-right-tool)
2. [How a plugin runs](#2-how-a-plugin-runs)
3. [Set up](#3-set-up)
4. [Study the site first](#4-study-the-site-first)
5. [Walkthrough: a complete plugin](#5-walkthrough-a-complete-plugin)
6. [The data you return](#6-the-data-you-return)
7. [Networking](#7-networking)
8. [Parsing HTML](#8-parsing-html)
9. [Sites that need more than HTML](#9-sites-that-need-more-than-html)
10. [Search filters](#10-search-filters)
11. [Template plugins](#11-template-plugins)
12. [Testing](#12-testing)
13. [Build, validate and try it live](#13-build-validate-and-try-it-live)
14. [Publish and update](#14-publish-and-update)
15. [Limits of the sandbox](#15-limits-of-the-sandbox)
16. [Troubleshooting](#16-troubleshooting)
17. [Checklist before you open a pull request](#17-checklist-before-you-open-a-pull-request)
18. [ABI reference](#18-abi-reference)

Run the commands on this page from the root of this repository.

## 1. Pick the right tool

There are three ways to add a site. Use the simplest one that works.

| | Recipe | Rust plugin | Template plugin |
|---|---|---|---|
| What it is | One JSON file in `sources/` | A Rust crate in `plugins/<id>/` | A Rust crate that reads every site built on one site theme |
| Needs Rust | No | Yes | Yes |
| Good for | Plain HTML sites | JSON APIs, images or chapters inside scripts, POST requests, odd markup | A theme many sites share (Madara, MangaThemesia...) |
| Guide | [RECIPES.md](RECIPES.md) | This page | This page, [section 11](#11-template-plugins) |

A recipe is enough when the chapter list is in the series page's HTML and the page
images are `<img>` tags in the chapter's HTML. Open the site, use the browser's
**View page source** (not the inspector, which shows the page after JavaScript ran),
and search for a chapter link and an image address. If both are there as plain tags,
write a recipe. If they only appear inside `<script>`, come from a separate request,
or aren't there at all, write a Rust plugin.

## 2. How a plugin runs

A plugin is a small Rust crate compiled to WebAssembly (`wasm32-unknown-unknown`).
The app runs it in a sandbox with the [wasmi](https://github.com/wasmi-labs/wasmi)
interpreter. Inside the sandbox the plugin has no files, no sockets, no threads and no
clock. Everything it needs from the outside world goes through four host functions:
`http`, `log`, `now` and `site`. The SDK wraps them, so you never call them yourself.

What happens when someone opens a series:

```
App                                   Plugin (fresh instance every call)
───                                   ──────────────────────────────────
Details { key: "/series/night-owl" }  ─► Source::new()
                                         Source::details("/series/night-owl")
                                           http::get(".../series/night-owl")
         ◄─ host runs the request  ─────    (cookies, user agent, redirects,
            through the app's client         Cloudflare handled by the app)
                                         parse the HTML into MangaDetails
         ◄─ MangaDetails as JSON  ──────
Chapters { key: "/series/night-owl" } ─► Source::new()   (a new instance)
                                         Source::chapters(...)
```

Four things follow from this design, and they shape how you write a plugin:

- **Every call starts fresh.** The app creates a new instance for each request and
  calls `Source::new()` again. Fields on your struct and `static` values don't survive
  between calls. Anything you need later (an id, a slug) must be inside the **key**
  you return, because the key is the only thing the app hands back.
- **`info()` runs without `new()`.** The app asks for `SourceInfo` when it installs and
  validates the plugin. Keep `info()` free of network calls.
- **The host does the networking.** Requests share the app's cookie jar, user agent,
  DNS-over-HTTPS setting and Cloudflare clearance. When a site shows a bot check, the
  app first retries in a hidden WebView, and if that fails it asks the user to verify
  in a browser. Your plugin only sees real content or an error.
- **Calls are bounded.** Each call has a fuel budget (roughly tens of seconds of work)
  and a 256 MB memory cap. A plugin that loops forever is stopped, not the app.

## 3. Set up

You need Rust (stable) with the WebAssembly target:

```
rustup target add wasm32-unknown-unknown
cargo test            # checks that everything builds natively
```

The SDK, `noctra-plugin-sdk`, lives in the app repository
([TRMNL/NoctraReader](https://github.com/TRMNL/NoctraReader), `crates/plugin-sdk`).
Cargo fetches it from git, and `Cargo.lock` pins the commit. Run
`cargo update -p noctra-plugin-sdk` when you need a newer SDK.

Create the crate:

```
plugins/
  mysource/
    Cargo.toml
    icon.png        # optional, square, at least 96 px
    src/lib.rs
```

```toml
# plugins/mysource/Cargo.toml
[package]
name = "mysource"
version = "1.0.0"                 # bump this to push an update to users
edition.workspace = true
license.workspace = true
description = "One line shown in the plugin browser."

[lib]
crate-type = ["cdylib", "rlib"]   # cdylib → .wasm for the app, rlib → native unit tests

[dependencies]
noctra-plugin-sdk.workspace = true
# Add these only if you need them:
# serde = { version = "1", features = ["derive"] }
# serde_json = "1"
```

The workspace picks up every folder under `plugins/` automatically. The crate name
doesn't have to match the plugin id, but keeping them the same avoids confusion.

## 4. Study the site first

Ten minutes in a desktop browser saves an hour of guessing. Write down:

1. **Listing pages.** The address of the popular list, the latest-updates list and
   search, and how each takes a page number. Note what a next page looks like
   (a `rel="next"` link, a "page=3" link, or only a "Load more" button).
2. **Series page.** Where the title, cover, description, authors, genres and status
   are. Whether the chapter list is in the page source or loaded afterwards (look in
   the browser's **Network** tab, filtered to Fetch/XHR, while the page loads).
3. **Chapter page.** Whether the images are `<img>` tags in the source, inside a
   `<script>`, or loaded by a separate request. Check `data-src`, `data-lazy-src` and
   `srcset` as well as `src`; lazy loading usually puts a placeholder in `src`.
4. **Image headers.** Open one image address in a new tab. If it fails there but works
   on the page, the image server checks the `Referer` header.
5. **Bot protection.** A "Just a moment..." page means Cloudflare. The app handles
   this, but note which sections are protected.

Then save one copy of each page's source (listing, series, chapter). These become
your test fixtures.

Write what you found at the top of `lib.rs` with the date. When the site changes
months later, whoever fixes the plugin starts from that note.

## 5. Walkthrough: a complete plugin

This is a complete plugin for an imaginary site, Moonlit Comics, at
`https://example.com`. The site has:

- `/list?sort=views&page=N` (popular) and `/list?sort=new&page=N` (latest), with each
  series in a `div.card`, and `a[rel=next]` when there is another page.
- `/search?q=QUERY&page=N`, with the same markup.
- `/series/<slug>`, a series page with an info list and the chapters in `ul.chapters`.
- `/series/<slug>/<chapter>`, a chapter page with lazy-loaded images in `div.reader`.

This code compiles and its tests pass; you can copy it as a starting point.

```rust
//! Moonlit Comics.
//!
//! Site layout (December 2026):
//! * `/list?sort=views&page=N` and `/list?sort=new&page=N` list `div.card` items;
//!   `/search?q=Q&page=N` uses the same markup. A next page has `a[rel=next]`.
//! * `/series/<slug>` is a series page; its chapters are `ul.chapters li`.
//! * `/series/<slug>/<chapter>` shows the pages as lazy `img` tags in `div.reader`.

use noctra_plugin_sdk::prelude::*;

const BASE: &str = "https://example.com";

pub struct Moonlit;

impl Source for Moonlit {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "moonlit".into(), // stable forever: library entries reference it
            name: "Moonlit Comics".into(),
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
        let doc = http::get(format!("{BASE}/list?sort=views&page={page}")).html()?;
        parse_listing(&doc)
    }

    fn latest(&self, page: u32) -> Result<MangaPage> {
        let doc = http::get(format!("{BASE}/list?sort=new&page={page}")).html()?;
        parse_listing(&doc)
    }

    fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
        let doc = http::get(format!("{BASE}/search?q={}&page={page}", encode(query))).html()?;
        parse_listing(&doc)
    }

    fn details(&self, key: &str) -> Result<MangaDetails> {
        let doc = http::get(absolute_url(BASE, key)).html()?;
        parse_details(&doc, key)
    }

    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> {
        let doc = http::get(absolute_url(BASE, key)).html()?;
        parse_chapters(&doc, noctra_plugin_sdk::now())
    }

    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> {
        let doc = http::get(absolute_url(BASE, chapter_key)).html()?;
        parse_pages(&doc)
    }
}

export_source!(Moonlit);

pub fn parse_listing(doc: &Html) -> Result<MangaPage> {
    let mut items = Vec::new();
    for card in doc.select_all("div.card")? {
        let Some(link) = card.select_first("a[href]")? else { continue };
        let Some(href) = link.attr("href") else { continue };
        let Some(title) = card.select_first("h3")?.map(|h| h.text_trimmed()).filter(|t| !t.is_empty()) else {
            continue;
        };
        let cover = card.select_first("img")?.and_then(image_src).map(|src| absolute_url(BASE, src));
        items.push(MangaEntry { key: path_of(href), title, cover_url: cover });
    }
    let has_next = doc.select_first("a[rel=next]")?.is_some();
    Ok(MangaPage { items, has_next })
}

pub fn parse_details(doc: &Html, key: &str) -> Result<MangaDetails> {
    let title = doc.text_of("h1")?.ok_or_else(|| PluginError::parse("series title not found"))?;
    let info = |label: &str| -> Result<Vec<String>> {
        let css = format!(r#"dl.info dt[data-k="{label}"] + dd a"#);
        Ok(doc.select_all(&css)?.iter().map(|a| a.text_trimmed()).collect())
    };
    Ok(MangaDetails {
        key: key.to_owned(),
        title,
        cover_url: doc.meta("og:image"),
        url: Some(absolute_url(BASE, key)),
        description: doc.text_of("div.summary")?,
        authors: info("author")?,
        artists: info("artist")?,
        genres: info("genre")?,
        status: doc
            .text_of(r#"dl.info dt[data-k="status"] + dd"#)?
            .map(|s| PublishStatus::parse(&s))
            .unwrap_or_default(),
    })
}

/// Newest first, the order the site lists them in.
pub fn parse_chapters(doc: &Html, now: i64) -> Result<Vec<ChapterEntry>> {
    let mut chapters = Vec::new();
    for row in doc.select_all("ul.chapters li")? {
        let Some(link) = row.select_first("a[href]")? else { continue };
        let Some(href) = link.attr("href") else { continue };
        let title = link.text_trimmed();
        chapters.push(ChapterEntry {
            key: path_of(href),
            number: parse_chapter_number(&title),
            title: Some(title).filter(|t| !t.is_empty()),
            uploaded_at: row.select_first("span.date")?.and_then(|d| parse_relative_date(&d.text_trimmed(), now)),
            url: Some(absolute_url(BASE, href)),
        });
    }
    Ok(chapters)
}

pub fn parse_pages(doc: &Html) -> Result<Vec<PageEntry>> {
    let pages: Vec<PageEntry> = doc
        .select_all("div.reader img")?
        .into_iter()
        .filter_map(image_src)
        .enumerate()
        .map(|(i, src)| PageEntry {
            index: i as u32,
            url: absolute_url(BASE, src),
            headers: vec![("Referer".into(), format!("{BASE}/"))],
        })
        .collect();
    if pages.is_empty() {
        return Err(PluginError::parse("no page images on the chapter page"));
    }
    Ok(pages)
}

/// Lazy-loaded images keep the real address in `data-src`; `src` is a placeholder.
fn image_src(img: ElementRef<'_>) -> Option<&str> {
    img.attr("data-src").or_else(|| img.attr("src")).map(str::trim).filter(|s| !s.is_empty() && !s.starts_with("data:"))
}

/// `/series/foo` from `https://example.com/series/foo/`, so keys don't depend on how
/// the site happens to write a link.
fn path_of(href: &str) -> String {
    let path = href.strip_prefix(BASE).unwrap_or(href);
    let path = path.split(['?', '#']).next().unwrap_or(path).trim_end_matches('/');
    if path.is_empty() { "/".into() } else { path.to_owned() }
}

/// Percent-encodes a search query, spaces as `+`.
fn encode(q: &str) -> String {
    let mut out = String::new();
    for b in q.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
```

Notice the shape, because it is the same in every good plugin:

- **The `Source` methods are thin.** Each one builds a URL, makes one request and hands
  the result to a `parse_*` function.
- **The `parse_*` functions are pure.** They take `&Html` (or `&str`) and return data.
  They never touch the network or the clock (`now` is passed in), so tests can run
  them on saved HTML. [Section 12](#12-testing) shows the tests for this plugin.
- **Missing optional data is skipped, missing required data is an error.** A card
  without a title is skipped, so one advert doesn't break the page. A series page
  without a title, or a chapter without images, returns `PluginError::Parse`, which
  tells the user the site probably changed.
- **Keys are normalised.** `path_of` strips the domain, query string, fragment and
  trailing slash, so the same series always gets the same key.

Every method you leave out returns `Unsupported`. A useful source needs `popular` (or
`latest`), `search`, `details`, `chapters` and `pages`. Set `supports_latest: false`
when the site has no latest-updates list.

## 6. The data you return

All types come from `noctra_plugin_sdk::prelude::*`.

### `SourceInfo`

| Field | Meaning |
|---|---|
| `id` | Lowercase, no spaces, unique across the repository. **Never change it**: the library, history and backups reference it. |
| `name` | What users see. |
| `version` | Use `env!("CARGO_PKG_VERSION")` so it always matches `Cargo.toml`. |
| `base_url` | The site's address without a trailing slash. The app sends it as `Referer` when it loads covers, and it opens it for browser verification. |
| `lang` | An ISO 639-1 code such as `en`, `es`, `pt-BR`, or `all` for multilingual sources. |
| `nsfw` | `true` if the source is mainly adult content. The app labels it 18+. |
| `supports_latest` | `false` if you don't implement `latest`. |

### Keys

A key is an opaque string the plugin chooses and the app stores. The app passes it back
unchanged to `details`, `chapters` and `pages`. Usually it is the site path, such as
`/series/night-owl`.

- **Keep keys stable across versions.** If version 1.1 produces different keys from
  1.0, every library entry made with 1.0 stops working.
- **Prefer paths over full URLs**, so a change of domain only needs a new `BASE`.
- **Put everything you need inside the key.** If `pages` needs a numeric chapter id
  that is only on the series page, encode it in the chapter key
  (`/series/night-owl/12#id=8812`) and split it back out in `pages`.

### `MangaPage` and `MangaEntry`

`popular`, `latest` and `search` return a `MangaPage { items, has_next }`. Each item is
a `MangaEntry { key, title, cover_url }`. Pages start at 1. Set `has_next` only when
there really is another page: when it is `true` the app asks for the next one as the
user scrolls. If the site gives no clue, a common rule is "the page was full", such as
`items.len() >= 20`.

### `MangaDetails`

| Field | Notes |
|---|---|
| `key` | Return the key you were given. |
| `title` | Required. |
| `cover_url` | Absolute URL. `og:image` is a good fallback. |
| `url` | The series page on the site, for "Open in browser" and sharing. |
| `description` | Plain text. Use `text_trimmed()` rather than inner HTML. |
| `authors`, `artists`, `genres` | One string per name, no commas inside. |
| `status` | `PublishStatus::parse(label)` understands Ongoing, Completed, Hiatus, Cancelled and common variants. Anything else is `Unknown`. |

### `ChapterEntry`

Return chapters **newest first**, which is the order most sites list them in. The
app keeps your order, and uses it to work out which chapters are new and which comes
next.

| Field | Notes |
|---|---|
| `key` | Stable, unique within the series. |
| `title` | What the user sees, such as `Chapter 12: Last Run`. |
| `number` | `parse_chapter_number` handles `Chapter 12`, `Ch. 12.5` and URLs ending in `/chapter/8`. Trackers (MyAnimeList, AniList) and the chapter forecast use it, so fill it in whenever the site shows one. Use `None` for extras without a number. |
| `uploaded_at` | Unix seconds. `parse_relative_date(label, now)` reads "3 days ago", "yesterday" and similar. For absolute dates you parse the site's own format. |
| `url` | The chapter on the site. |

### `PageEntry`

`PageEntry { index, url, headers }`. `index` counts from 0 in reading order. Put any
header the image server needs into `headers`, usually
`("Referer".into(), format!("{BASE}/"))`. The app sends these headers when it
downloads the page and when it saves it for offline reading.

### Errors

Return `Result<T>`, which is `Result<T, PluginError>`. The app reacts to each kind:

| Error | When to use it | What the app does |
|---|---|---|
| `PluginError::Http { status, message }` | The SDK returns it for network failures and non-2xx answers. | Shows a network error with a retry. |
| `PluginError::Challenge { url }` | The host raises it when a bot check can't be passed automatically. You rarely create it yourself. | Offers "Verify in browser", then retries. |
| `PluginError::parse("...")` | Something required isn't on the page. | Says the site layout probably changed. |
| `PluginError::Unsupported { method }` | The default for methods you don't implement. | Hides or disables that feature. |
| `PluginError::other("...")` | Anything else. | Shows the message. |

Write parse messages that help whoever fixes the plugin: `"chapter list not found"`
is better than `"parse failed"`.

## 7. Networking

```rust
// GET and parse as HTML
let doc = http::get(url).html()?;

// GET and deserialize JSON into your own type
let reply: SearchReply = http::get(url).header("Accept", "application/json").json()?;

// POST a form
let res = http::post(format!("{BASE}/ajax/chapters"), format!("series_id={id}"))
    .header("Content-Type", "application/x-www-form-urlencoded")
    .header("X-Requested-With", "XMLHttpRequest")
    .send()?;

// Look at the raw response
let res = http::get(url).send()?;
res.status();               // u16, always 2xx here: other statuses are errors
res.url();                  // final URL after redirects
res.header("content-type"); // case-insensitive
res.text();                 // body as &str
res.html();                 // body parsed as HTML
```

Things to know:

- **Non-2xx is an error.** `send()`, `html()` and `json()` return `PluginError::Http`
  for any status outside 200 to 299. If a site returns 404 for an empty search, catch
  it: `match http::get(url).send() { Err(PluginError::Http { status: Some(404), .. }) => ..., other => ... }`.
- **Redirects are followed.** Use `res.url()` if you need to know where you ended up,
  for example when a search with one result jumps straight to the series page.
- **Cookies and user agent come from the app.** Don't set `User-Agent` or `Cookie`
  yourself: the app's values are the ones that passed Cloudflare. Do set `Referer`,
  `Accept` and `X-Requested-With` when the site needs them.
- **Bodies are text.** Requests and responses carry UTF-8 strings, which covers HTML,
  JSON and forms. Images never pass through the plugin: you return their URLs and the
  app downloads them.
- **Encode what you put in a URL.** Search queries need percent-encoding (see `encode`
  in the walkthrough). Most sites accept `+` for spaces in a query string.
- **Be polite.** Make as few requests as you can. If the series page already has the
  chapter list, `details` and `chapters` both read the same page; the app caches
  pages it loaded through the browser for a couple of minutes, but direct requests
  aren't cached, so don't fetch the same page twice inside one call.

### Bot checks (Cloudflare and similar)

You don't need code for this. When a response is a challenge (a `cf-mitigated`
header, or a 403/429/503 with a "Just a moment..." page, Cloudflare Turnstile or
DDoS-Guard), the host:

1. retries a GET in a hidden WebView that shares the app's cookies,
2. remembers that section of the site (host plus first path segment) for 15 minutes,
   and sends later requests there straight to the WebView,
3. if the WebView can't pass either, returns `PluginError::Challenge` so the user can
   verify by hand, after which the clearance cookie is shared with the plugin.

POST requests can't go through the WebView. If a protected site needs a POST,
make a GET to the same section first so the clearance cookie is set.

## 8. Parsing HTML

The SDK re-exports [`scraper`](https://docs.rs/scraper) and adds two extension traits,
so you rarely build a `Selector` by hand.

| On `Html` (`DocumentExt`) | Returns |
|---|---|
| `doc.select_first(css)?` | `Option<ElementRef>` |
| `doc.select_all(css)?` | `Vec<ElementRef>` |
| `doc.text_of(css)?` | Trimmed text of the first match, `None` if missing or empty |
| `doc.attr_of(css, "href")?` | An attribute of the first match |
| `doc.meta("og:title")` | `content` of `<meta property=...>` or `<meta name=...>` |

| On `ElementRef` (`ElementExt`) | Returns |
|---|---|
| `el.text_trimmed()` | Text with whitespace runs collapsed |
| `el.attr("src")` | `Option<&str>` |
| `el.select_first(css)?`, `el.select_all(css)?` | Searches inside the element |

Text helpers (in the prelude unless noted):

| Helper | Example |
|---|---|
| `absolute_url(base, href)` | `/a`, `//cdn/a`, `a` and `https://...` all become absolute |
| `parse_chapter_number(label)` | `"Ch. 12.5"` → `Some(12.5)` |
| `parse_relative_date(label, now)` | `"2 days ago"` → `now - 172800` |
| `noctra_plugin_sdk::text::collapse_whitespace(s)` | `" a \n b "` → `"a b"` |
| `noctra_plugin_sdk::now()` | Current Unix time from the host |
| `noctra_plugin_sdk::log(msg)` | Writes to the device log (logcat) |

Selectors are ordinary CSS: `div.card > a[href^="/series/"]`, `img[data-src]`,
`dt + dd`, `li:nth-child(2)`, `:not(.ad)`. Two things that trip people up:

- **No `:contains()` and no XPath.** Mihon extensions use Jsoup, which has
  `:contains("Status")`; CSS doesn't. Select the rows and compare the text in Rust:
  ```rust
  let status = doc
      .select_all("div.info-row")?
      .into_iter()
      .find(|row| row.text_trimmed().starts_with("Status"))
      .and_then(|row| row.select_first("span.value").ok().flatten())
      .map(|v| PublishStatus::parse(&v.text_trimmed()))
      .unwrap_or_default();
  ```
- **The parser sees the source, not the live page.** Anything added by JavaScript
  after the page loads isn't there. Always check selectors against the saved source.

Common patterns:

- **Lazy images**: try `data-src`, `data-lazy-src`, `data-original`, then `src`, and
  skip `data:` placeholders. For `srcset`, take the last (largest) candidate.
- **Titles in two places**: fall back from the visible heading to `og:title`, and strip
  a " | Site Name" suffix.
- **Adverts and "related series" blocks** often reuse the same classes. Scope your
  selector to the main container, or keep only links that start with the series path.
- **Duplicate chapter links** ("First chapter", "Continue reading" buttons): keep the
  first link per key, and prefer the one with a real label.

## 9. Sites that need more than HTML

### A JSON API

Many modern sites load data from an API you can see in the Network tab. Calling it
directly is faster and more stable than parsing HTML. Add `serde` to your crate and
describe only the fields you use:

```rust
use serde::Deserialize;

const API: &str = "https://api.example.com/v1";

#[derive(Deserialize)]
struct SearchReply {
    data: Vec<ApiSeries>,
    has_more: bool,
}

#[derive(Deserialize)]
struct ApiSeries {
    slug: String,
    title: String,
    cover: Option<String>,
}

fn search(&self, query: &str, page: u32) -> Result<MangaPage> {
    let reply: SearchReply = http::get(format!("{API}/series?q={}&page={page}", encode(query)))
        .header("Accept", "application/json")
        .json()?;
    Ok(MangaPage {
        has_next: reply.has_more,
        items: reply.data.into_iter().map(|s| MangaEntry { key: s.slug, title: s.title, cover_url: s.cover }).collect(),
    })
}
```

A JSON field that doesn't match your type is a `PluginError::Parse` that names the
field, which makes API changes easy to spot. Use `Option<T>` and `#[serde(default)]`
for fields that are sometimes missing.

### Data inside a `<script>`

Chapter lists and page images are often in a script, such as
`var images = ["https://...", ...];` or a Next.js / Astro payload. Find the text
around it and decode the JSON:

```rust
/// The array after `var images = ` in the chapter page.
fn script_images(body: &str) -> Option<Vec<String>> {
    let start = body.find("var images = ")? + "var images = ".len();
    let end = start + body[start..].find("];")? + 1;
    serde_json::from_str(&body[start..end]).ok()
}
```

Use `http::get(url).send()?` and `res.text()` to get the raw body. Payloads embedded
in HTML attributes are HTML-escaped (`&quot;`) and JSON inside scripts often escapes
slashes (`\/`): undo those before searching. `plugins/asurascans` shows a robust
version that collects image URLs from tags and scripts and keeps only the folder with
the most images.

### Chapters from a second request

WordPress sites often load the chapter list with a POST to `admin-ajax.php` or a GET
to `<series>/ajax/chapters/`. Copy the request from the Network tab, including the
form fields and the `X-Requested-With` header, and make the same call in `chapters`.
`plugins/madara` does exactly this.

### Encoded or scrambled data

Base64 page lists can be decoded in plain Rust (`templates/kit` has
`base64_decode`). Images that are scrambled and reassembled on a canvas, as on some
Japanese publisher sites, can't be read: the plugin never sees image bytes.

## 10. Search filters

Filters (genres, status, sort order...) are optional. Return them from `filters()` and
read the user's choices in `filtered_search()`. Without `filters()`, the app shows no
filter button.

```rust
fn filters(&self) -> Result<Vec<Filter>> {
    Ok(vec![
        Filter::Select {
            id: "sort".into(),
            name: "Sort by".into(),
            options: vec![FilterOption::new("views", "Most viewed"), FilterOption::new("new", "Latest")],
            default: Some("views".into()),
        },
        Filter::Multi {
            id: "genre".into(),
            name: "Genres".into(),
            options: vec![FilterOption::new("action", "Action"), FilterOption::new("drama", "Drama")],
            can_exclude: false,
        },
        Filter::Text { id: "author".into(), name: "Author".into() },
    ])
}

fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
    let mut url = format!("{BASE}/search?q={}&page={page}", encode(query));
    if let Some(sort) = filters.get("sort") {
        url.push_str(&format!("&sort={sort}"));
    }
    for genre in filters.included("genre") {
        url.push_str(&format!("&genre[]={genre}"));
    }
    if let Some(author) = filters.get("author") {
        url.push_str(&format!("&author={}", encode(author)));
    }
    let doc = http::get(url).html()?;
    parse_listing(&doc)
}
```

- `FilterOption::new(id, name)`: the user sees `name`, you get `id` back. Use the
  site's own value as the id so you can put it straight into the URL.
- `filters.get(id)` is the chosen option of a select, or the text of a text filter.
  `filters.included(id)` and `filters.excluded(id)` are the choices of a multi filter
  (`excluded` only when `can_exclude: true`).
- Filters left at their default are absent, so always handle "no choice".
- **The query may be empty.** That means "list what the filters match". Make sure your
  URL works without `q`.
- If `filtered_search` is defined, it handles every search, including plain ones with
  no filters, so `search` can simply call it with `&Filters::default()`.
- Building the genre list from the site's own search page (as `plugins/madara` does)
  keeps it up to date, but costs a request each time the filter sheet opens. A fixed
  list in the code is fine for sites whose genres rarely change.

## 11. Template plugins

A template is one reader for every site built on a common site theme, such as Madara.
It isn't listed as a source by itself. When someone adds an extension list such as
`github.com/keiyoushi/extensions` in the app, each site on that theme installs as a
copy of the template, and the app tells the copy which site it is reading.

Mark the crate as a template in `Cargo.toml`:

```toml
[package.metadata.noctra]
template = true

[dependencies]
noctra-plugin-sdk.workspace = true
noctra-template-kit = { path = "../../templates/kit" }
```

Read the site with `noctra_plugin_sdk::site()`, or the `Site` helper from the kit,
instead of a `BASE` constant:

```rust
use noctra_plugin_sdk::prelude::*;
use noctra_template_kit::Site;

/// Used when there is no site: during validation and in unit tests.
const EXAMPLE: &str = "https://example.com";

pub struct MyTheme {
    site: Site,
}

impl Source for MyTheme {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "mytheme".into(),
            name: "My Theme".into(),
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
        let list = self.site.option("list_path").unwrap_or("/manga");
        let doc = http::get(self.site.url(&format!("{list}/?page={page}"))).html()?;
        let item = self.site.selector("list_item", "div.item");
        // ... parse `doc` with `item`, using self.site.key(href) for keys
        todo!()
    }
}

export_source!(MyTheme);
```

- The app replaces the template's `id`, `name`, `base_url`, `lang` and `nsfw` with the
  site's own, so `info()` only needs sensible placeholders.
- `Site::option(key)` reads a site-specific setting, `Site::flag(key, default)` reads
  `"true"`/`"false"`, and `Site::selector(key, default)` uses the site's selector only
  when it is valid CSS (Jsoup selectors such as `:contains()` fall back to your
  default).
- `Site::key(href)` makes keys relative to the site, so they survive a change of
  domain.
- `tools/keiyoushi_sites.py` decides which Keiyoushi extensions a template reads and
  which options each site gets. Add your theme there, and run it to write
  `sites/keiyoushi.json`.
- Try a template against a real site by passing its address, with options as JSON:

  ```
  cargo xtask smoke madara https://manhuaus.com "solo"
  NOCTRA_SITE_OPTIONS='{"legacy":"true"}' cargo xtask smoke mangabox https://www.mangabats.com "solo"
  ```

`templates/kit` also has helpers every theme needs: `image_url` (lazy images and
`srcset`), `parse_status` and `parse_date` (many languages), `labelled` (an info row by
its label), `form` and `encode` (form bodies and queries), and `select_filter`,
`multi_filter` and `collect_options` for filters. Look there before writing your own.

## 12. Testing

Tests run natively with `cargo test`; no device or emulator needed. Because the
parsers are pure functions, you test them on HTML copied from the site. These are the
tests for the walkthrough plugin:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &str = r#"
      <div class="card"><a href="/series/night-owl/"><img src="data:image/gif;base64,R0lGOD" data-src="/covers/night-owl.webp"><h3> Night  Owl </h3></a></div>
      <div class="card"><a href="https://example.com/series/tide?ref=home"><img src="/covers/tide.jpg"><h3>Tide</h3></a></div>
      <div class="card ad"><a href="https://ads.example.net/">Advert</a></div>
      <a rel="next" href="/list?sort=views&page=2">Next</a>"#;

    const SERIES: &str = r#"<html><head><meta property="og:image" content="https://example.com/covers/night-owl.webp"></head><body>
      <h1>Night Owl</h1>
      <div class="summary">A courier who only works after dark.</div>
      <dl class="info">
        <dt data-k="author">Author</dt><dd><a href="/author/kim">Kim Ara</a></dd>
        <dt data-k="genre">Genres</dt><dd><a href="/genre/action">Action</a> <a href="/genre/drama">Drama</a></dd>
        <dt data-k="status">Status</dt><dd>Ongoing</dd>
      </dl>
      <ul class="chapters">
        <li><a href="/series/night-owl/12">Chapter 12 - Last Run</a><span class="date">2 days ago</span></li>
        <li><a href="/series/night-owl/11.5">Chapter 11.5</a><span class="date">last week</span></li>
      </ul></body></html>"#;

    const CHAPTER: &str = r#"<div class="reader">
      <img data-src="https://cdn.example.com/night-owl/12/01.webp">
      <img data-src="https://cdn.example.com/night-owl/12/02.webp">
    </div>"#;

    #[test]
    fn listing() {
        let page = parse_listing(&Html::parse_document(LISTING)).unwrap();
        assert_eq!(page.items.len(), 2, "the advert has no title and is skipped");
        assert_eq!(page.items[0].key, "/series/night-owl");
        assert_eq!(page.items[0].title, "Night Owl");
        assert_eq!(page.items[0].cover_url.as_deref(), Some("https://example.com/covers/night-owl.webp"));
        assert_eq!(page.items[1].key, "/series/tide", "absolute link and query string removed");
        assert!(page.has_next);
    }

    #[test]
    fn details() {
        let d = parse_details(&Html::parse_document(SERIES), "/series/night-owl").unwrap();
        assert_eq!(d.title, "Night Owl");
        assert_eq!(d.authors, ["Kim Ara"]);
        assert_eq!(d.genres, ["Action", "Drama"]);
        assert_eq!(d.status, PublishStatus::Ongoing);
        assert_eq!(d.description.as_deref(), Some("A courier who only works after dark."));
    }

    #[test]
    fn chapters() {
        let now = 1_000_000;
        let ch = parse_chapters(&Html::parse_document(SERIES), now).unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].key, "/series/night-owl/12");
        assert_eq!(ch[0].number, Some(12.0));
        assert_eq!(ch[0].uploaded_at, Some(now - 2 * 86_400));
        assert_eq!(ch[1].number, Some(11.5));
    }

    #[test]
    fn pages() {
        let pages = parse_pages(&Html::parse_document(CHAPTER)).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[1].index, 1);
        assert!(pages[1].url.ends_with("/02.webp"));
        assert!(parse_pages(&Html::parse_document("<p>gone</p>")).is_err());
    }
}
```

Tips:

- **Use real markup.** Trim the saved source down to the parts your selectors touch,
  but keep the structure (wrappers, odd attributes, comments) as the site has it.
  Note where and when it came from: `// Copied from example.com (December 2026).`
- **Test the awkward cases**: an advert in the list, a chapter without a date, a
  decimal chapter number, the last page of results, a page without images.
- **Pass `now` in** so relative dates are testable.
- **Network calls fail in tests** with "networking is only available inside the
  Noctra host", and `site()` returns `None`. That is why the network stays in the
  `Source` methods and the logic stays in the parsers.
- For a whole real page, keep it in `plugins/<id>/tests/fixtures/` and load it with
  `include_str!("../tests/fixtures/series.html")`.

CI also runs `cargo fmt --all --check` and `cargo clippy --all-targets -- -D warnings`,
so run both before you push.

## 13. Build, validate and try it live

```
cargo xtask plugins                    # build every plugin, validate it, write dist/repo/
cargo xtask smoke mysource "query"     # run your plugin against the live site
```

`cargo xtask plugins` compiles each crate to wasm, loads it into the same runtime the
app uses, checks its ABI version and `info()`, makes sure no two plugins share an id,
and writes a complete repository to `dist/repo/` (`index.json`, `plugins/*.wasm`,
`icons/`).

`cargo xtask smoke` runs the real thing against the real site, through the app's own
HTTP client: popular, search, filters, details, chapters, and pages of the newest
chapter. It prints what it found, so you can see at a glance whether titles, numbers
and image URLs look right:

```
loaded Moonlit Comics 1.0.0 (https://example.com)
popular: 24 items, has_next=true
  - Night Owl [/series/night-owl]
search 'night': 3 items
filters: none (...)
details: 'Night Owl' status=Ongoing genres=["Action", "Drama"]
chapters: 12
  newest: Some("Chapter 12 - Last Run") #Some(12.0)
pages: 38 (first: https://cdn.example.com/night-owl/12/01.webp)
```

The smoke test has no WebView, so it can't pass a Cloudflare check. If a site always
challenges, test it on a device instead.

### On a device or emulator

Serve the built repository and add it in the app:

```
python3 -m http.server 8000 --directory dist/repo
```

In the app, go to *Plugins → Repositories* and add `http://10.0.2.2:8000` (the
emulator's address for your computer) or `http://<your computer's LAN IP>:8000`
for a phone on the same network. Install your plugin from *Plugins*. Watch the
device log for your `log(...)` lines with `adb logcat | grep -i noctra`.

## 14. Publish and update

1. Open a pull request. The **Plugins** workflow checks formatting, runs clippy and the
   tests, and builds and validates every plugin. The **App compatibility** workflow
   builds the plugins against the newest app code.
2. Once merged to `main`, the workflow publishes the repository to the `repo` branch.
   Installed apps see the new plugin in *Plugins* the next time they refresh.
3. **To ship a fix, bump `version` in `Cargo.toml`.** Apps offer an update only when the
   version is higher (compared as semver). A change without a version bump reaches
   nobody who already installed the plugin.

Versioning: bump the patch (1.0.0 → 1.0.1) for fixes, the minor (1.0 → 1.1) for new
features such as filters. Never change `id` or the format of keys in an update.

### Hosting your own repository

Any static host works (GitHub Pages, a `raw.githubusercontent.com` branch, a plain web
server). Serve `dist/repo/` as it is: `index.json` next to the `plugins/` and `icons/`
folders. Users add the address of the folder under *Plugins → Repositories*.

`index.json` looks like this (`cargo xtask plugins` writes it for you):

```json
{
  "schema": 1,
  "name": "Noctra plugins",
  "plugins": [
    {
      "id": "moonlit",
      "name": "Moonlit Comics",
      "version": "1.0.0",
      "abi": 1,
      "lang": "en",
      "nsfw": false,
      "base_url": "https://example.com",
      "description": "Moonlit Comics: an example source for the plugin guide.",
      "file": "plugins/moonlit-1.0.0.wasm",
      "icon": "icons/moonlit.png",
      "sha256": "42b33bfb6a9f…"
    }
  ],
  "templates": [],
  "sites": "sites/keiyoushi.json"
}
```

The app checks each download against `sha256`, so always rebuild the index after
changing a plugin. `templates` and `sites` are only present when the repository has
templates.

## 15. Limits of the sandbox

| Limit | Value | What it means for you |
|---|---|---|
| Fuel | 20 billion instructions per call | Plenty for parsing; avoid quadratic loops over huge pages. |
| Memory | 256 MB per call | Fine for any HTML page. Don't build giant strings in loops. |
| HTTP timeout | 60 s per request (15 s to connect) | Keep calls to a few requests each. |
| State | None between calls | Everything goes through keys. |
| Clock | `now()` only | `std::time::SystemTime` doesn't work in wasm. |
| Threads, files, sockets, randomness | Not available | Crates that need them won't build or will panic. |

Dependencies must compile for `wasm32-unknown-unknown`. Pure-Rust crates for parsing,
JSON, regex, base64 and dates usually do. Crates that open sockets (`reqwest`), need
an async runtime (`tokio`), or ask the OS for random numbers (some hashers and UUID
crates) don't. Each dependency also makes the `.wasm` larger; a typical plugin is
about 800 KB.

## 16. Troubleshooting

| Symptom | Likely cause and fix |
|---|---|
| Empty list, no error | The selector matches nothing in the page **source**. The content is added by JavaScript: look for an API or a script payload ([section 9](#9-sites-that-need-more-than-html)). |
| "parse error: series title not found" on some series | Those pages use different markup (a different template, adult warning page, removed series). Save one and add a test. |
| Covers or pages don't load, everything else works | The image server checks `Referer`. Add it to `PageEntry::headers`; for covers the app already sends `base_url` as Referer. Also check you aren't returning a lazy-load placeholder. |
| "Verify in browser" keeps coming back | The site blocks the app's user agent or the WebView. Try another user agent under Settings → Advanced. There is no plugin-side fix. |
| Library entries break after an update | The keys changed. Restore the old key format, or accept both in `details`/`chapters`/`pages`. |
| Chapters in the wrong order, wrong "next chapter" | Return chapters newest first. |
| No update offered to users | `version` in `Cargo.toml` wasn't bumped. |
| Infinite scrolling of the same page | `has_next` is always `true`, or the page number isn't in the URL. |
| Works in `smoke`, fails in the app | The site challenges the app's IP or user agent differently. Check `adb logcat`, and test the same network as the phone. |
| `plugin uses ABI N, this app supports ABI M` | The plugin and app were built with different SDK major versions. Update the app, or rebuild with the SDK the app uses. |
| Build error about `getrandom` or `std::time` | A dependency needs the OS. Replace it or turn off that feature. |

## 17. Checklist before you open a pull request

- [ ] A comment at the top of `lib.rs` describes the site layout and the date.
- [ ] `id` is unique, lowercase and final. `version` uses `env!("CARGO_PKG_VERSION")`.
- [ ] `lang` and `nsfw` are right.
- [ ] Keys are paths, normalised, and stable.
- [ ] Chapters are newest first and have `number` when the site shows one.
- [ ] Pages carry the `Referer` the image server needs.
- [ ] `has_next` is `false` on the last page.
- [ ] Parsers are pure functions with tests built on real markup.
- [ ] `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings` and `cargo test`
      pass.
- [ ] `cargo xtask plugins` passes and `cargo xtask smoke <id> "query"` looks right.
- [ ] The plugin is in the README's plugin table, with an `icon.png` if you have one.
- [ ] For an update: `version` is bumped and keys didn't change.

## 18. ABI reference

Most people never need this, because `export_source!` generates the exports. It is
here for anyone writing a plugin in another language or debugging the boundary. The
contract is defined in `crates/plugin-api` in the app repository; this is ABI
version 1.

The plugin exports:

| Export | Signature | Purpose |
|---|---|---|
| `noctra_abi_version` | `() -> u32` | Must equal the host's `ABI_VERSION` (1) |
| `noctra_alloc` / `noctra_dealloc` | `(len) -> ptr` / `(ptr, len)` | Guest memory for the request |
| `noctra_call` | `(ptr, len) -> u64` | JSON `Request` in, JSON `CallResult` out, packed as `ptr << 32 \| len` |
| `memory` | | The plugin's linear memory |

The host imports, in module `noctra`:

| Import | Signature | Purpose |
|---|---|---|
| `http` | `(ptr, len) -> u32` | Runs a JSON `HttpRequest`; returns the length of a waiting `CallResult<HttpResponse>` |
| `take` | `(dst)` | Copies the waiting result into plugin memory |
| `log` | `(level, ptr, len)` | Writes a UTF-8 log line |
| `now` | `() -> i64` | Unix seconds |
| `site` | `() -> u32` | Puts a waiting JSON `Option<SiteConfig>` (templates); read it with `take` |

Requests are JSON objects tagged by `method`, with arguments in `params`:

```json
{"method": "info"}
{"method": "popular", "params": {"page": 1}}
{"method": "latest", "params": {"page": 1}}
{"method": "search", "params": {"query": "night", "page": 1, "filters": {"genre": {"values": ["action"]}}}}
{"method": "filters"}
{"method": "details", "params": {"key": "/series/night-owl"}}
{"method": "chapters", "params": {"key": "/series/night-owl"}}
{"method": "pages", "params": {"chapter_key": "/series/night-owl/12"}}
```

Results are `{"ok": <value>}` or `{"err": {"kind": "parse", "message": "..."}}`, where
`kind` is one of `http`, `challenge`, `parse`, `unsupported` or `other`.

New optional fields and new request kinds keep the ABI version. Anything else bumps it,
and the app refuses plugins built for a different version.
