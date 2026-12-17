# Writing a source plugin

> Most sites don't need code: a recipe ([RECIPES.md](RECIPES.md)) is one JSON
> file. Write a Rust plugin when a recipe can't describe the site.

Run the commands on this page from the root of this repository.

A plugin is a small Rust crate compiled to `wasm32-unknown-unknown`. It implements the
`Source` trait from `noctra-plugin-sdk`. The app runs it in a sandbox, where it can only
reach the network through the host's HTTP client. That client shares cookies with the
app, including Cloudflare clearance.

## 1. Create the crate

```
plugins/
  mysource/
    Cargo.toml
    icon.png        # optional, square, ≥ 96 px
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
crate-type = ["cdylib", "rlib"]   # cdylib → .wasm, rlib → native unit tests

[dependencies]
noctra-plugin-sdk.workspace = true
```

The workspace picks up every folder under `plugins/` automatically.

## 2. Implement `Source`

```rust
use noctra_plugin_sdk::prelude::*;

const BASE: &str = "https://example.com";

pub struct MySource;

impl Source for MySource {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "mysource".into(),             // stable forever: library entries reference it
            name: "My Source".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            base_url: BASE.into(),
            lang: "en".into(),
            nsfw: false,
            supports_latest: true,
        }
    }

    fn new() -> Self { Self }

    fn popular(&self, page: u32) -> Result<MangaPage> {
        let doc = http::get(format!("{BASE}/popular?page={page}")).html()?;
        todo!("build MangaEntry values from `doc`")
    }

    fn details(&self, key: &str) -> Result<MangaDetails> { todo!() }
    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> { todo!() }
    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> { todo!() }
}

export_source!(MySource);
```

Each method you leave out returns `Unsupported`. A source that is useful needs `popular`
or `latest`, plus `search`, `details`, `chapters`, and `pages`.

**Search filters** (genres, status, sort order...) are optional. Return them from
`filters()` and read the user's choices in `filtered_search()`; the query may be empty,
which means "list what the filters match":

```rust
fn filters(&self) -> Result<Vec<Filter>> {
    Ok(vec![
        Filter::Select {
            id: "status".into(),
            name: "Status".into(),
            options: vec![FilterOption::new("", "All"), FilterOption::new("ongoing", "Ongoing")],
            default: Some(String::new()),
        },
        Filter::Multi { id: "genre".into(), name: "Genres".into(), options: genres, can_exclude: false },
        Filter::Text { id: "author".into(), name: "Author".into() },
    ])
}

fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
    let status = filters.get("status");        // chosen option of a select, or text
    let genres = filters.included("genre");    // chosen options of a multi
    todo!()
}
```

Without `filters()`, the app shows no filter button and `filtered_search` falls back to
`search` (or `popular` for an empty query).

**Keys** are opaque strings the plugin chooses, usually the site path such as
`/comics/foo-123`. The app stores them and passes them back. Keep them stable across
versions, or library entries break.

**Errors.** The host sees and handles these:

| Return | What the app does |
|---|---|
| `PluginError::Challenge { url }` | Opens a WebView so the user can pass the check, then retries. The SDK raises this for you on Cloudflare pages. |
| `PluginError::Http { status, message }` | Shows a network error. |
| `PluginError::Parse { message }` | Reports that the site layout probably changed. |

## 3. SDK helpers

- `http::get(url)` and `http::post(url, body)` return a builder. Chain `.header(k, v)`, then
  finish with `.send()`, `.html()`, or `.json::<T>()`.
- `DocumentExt` adds `select_first`, `select_all`, `text_of`, `attr_of`, and `meta`
  (for og: tags) to `scraper::Html`. `ElementExt` adds `text_trimmed`, `attr`,
  `select_first`, and `select_all` to elements.
- `absolute_url`, `parse_chapter_number`, `parse_relative_date(label, now)` (for
  example "3 days ago"), and `text::collapse_whitespace`.
- `now()` gives epoch seconds. `log("…")` writes to the device log.
- `PageEntry { index, url, headers }`. Set `Referer` here if the image CDN checks it.

Keep parsers as pure functions over `&str`, `&Html`, or both, and unit-test them on
saved HTML. Tests run natively with `cargo test` from the repository root.

## 4. Build, validate, try it live

```
cargo xtask plugins                       # builds every plugin, validates it, writes dist/repo/
cargo xtask smoke mysource "query"        # runs popular/search/details/chapters/pages against the site
```

`cargo xtask plugins` loads each `.wasm` into the same runtime the app uses and checks its
ABI version and `info()` before writing `index.json`.

## 5. Publish

Push to `main`. The **Plugins** workflow tests and rebuilds every plugin, then publishes
the result to the `repo` branch. Installed apps list the new plugin, or show an update when the version is
higher, in *Plugins*.

To host a repository of your own, serve `index.json` next to the `plugins/` and `icons/`
folders from any static host. Users add it under *Plugins → Repositories*.

## ABI reference (v1)

Most people never need this, because `export_source!` generates the exports. The
exports are:

| Export | Signature | Purpose |
|---|---|---|
| `noctra_abi_version` | `() -> u32` | Must equal the host's `ABI_VERSION` |
| `noctra_alloc` / `noctra_dealloc` | `(len) -> ptr` / `(ptr, len)` | Guest memory for the request |
| `noctra_call` | `(ptr, len) -> u64` | JSON `Request` in, JSON `CallResult` out, packed `ptr << 32 \| len` |

The host imports, in module `noctra`, are `http(ptr, len) -> u32`, `take(dst)`,
`log(level, ptr, len)`, and `now() -> i64`. Every call runs in a fresh instance with a
fuel limit and a 256 MB memory cap.
