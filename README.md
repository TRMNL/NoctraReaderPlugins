# Noctra plugins

Source plugins for Noctra, the Android manga reader. The app downloads plugins from
this repository's `repo` branch and runs them in a sandbox.

There are two ways to add a site:

- **A recipe** ([RECIPES.md](RECIPES.md)): one JSON file in `sources/` listing the
  site's addresses and where its titles, chapters and images are. No code, nothing
  to install. Start here.
- **A Rust plugin** ([PLUGINS.md](PLUGINS.md)): full control, for sites that need
  special handling (pages built by JavaScript, unusual markup).

| Plugin | Site | Language | Kind |
|---|---|---|---|
| `asurascans` | asurascans.com | English | Rust |
| `vortexscans` | vortexscans.org | English | Rust |
| `mangadex` | mangadex.org (through its public API) | English | Rust |
| `mangapark` | mangapark.net (through its GraphQL API) | English | Rust |
| `mangapill` | mangapill.com | English | Recipe |
| `madara` | Every site on the Madara theme | Any | Template |
| `mangathemesia` | Every site on the MangaThemesia theme | Any | Template |
| `zeistmanga` | Every site on the ZeistManga Blogger theme | Any | Template |
| `keyoapp` | Every site on Keyoapp (classic and v2 layouts) | Any | Template |
| `mangahub` | MangaHub and its mirrors | English | Template |
| `wpcomics` | Every site on the WPComics theme (NetTruyen and others) | Any | Template |
| `mangabox` | Mangakakalot, Manganato, Mangabat and their mirrors | English | Template |
| `mangacatalog` | Manga Catalog's one-series sites (Read Berserk, Read One Piece and others) | English | Template |
| `kingofshojo` | kingofshojo.com | English | Recipe (MangaThemesia) |
| `mangaread` | mangaread.org | English | Recipe (Madara) |
| `mangakatana` | mangakatana.com | English | Recipe |
| `manhuaus` | manhuaus.com | English | Recipe (Madara) |

## Templates and Keiyoushi

A **template** is one reader for every site built on a common site theme. It isn't
a source by itself: when someone adds a Mihon extension list such as
`github.com/keiyoushi/extensions` in the app, every Keiyoushi site built on Madara,
MangaThemesia, ZeistManga, Keyoapp, MangaHub, WPComics, MangaBox or Manga Catalog installs as a copy of the template, which gets the site's address and
settings from the app (`noctra_plugin_sdk::site()`). Noctra never runs Keiyoushi's own
code.

`tools/keiyoushi_sites.py` reads Keiyoushi's extension sources and writes
`sites/keiyoushi.json`: which extensions a template can read, with the site's own
selectors and paths. Extensions that replace the theme's parsing with their own code are
left out. The workflow runs it on every build and once a day, so the list follows
Keiyoushi. A template crate says `template = true` under `[package.metadata.noctra]`.

```
python3 tools/keiyoushi_sites.py ../extensions-source sites/keiyoushi.json
cargo xtask smoke madara https://manhuaus.com "solo"   # a template against one site
NOCTRA_SITE_OPTIONS='{"legacy":"true"}' cargo xtask smoke mangabox https://www.mangabats.com "solo"
```

## Layout

```
sources/<id>.json    one recipe per source (new files are picked up automatically)
plugins/<id>/        one Rust crate per source (new folders are picked up automatically)
  recipe/            the engine that turns a recipe into a plugin
  templates/kit/     helpers shared by template plugins
  tools/             keiyoushi_sites.py: which Keiyoushi sites the templates read
  xtask/             build tool: validates plugins with the app's own runtime
  RECIPES.md         how to write a recipe
  PLUGINS.md         how to write a Rust plugin
```

## Commands

Run these from the root of this repository. You need Rust with the `wasm32-unknown-unknown`
target installed (`rustup target add wasm32-unknown-unknown`).

```
cargo test                                   # parser unit tests (native)
cargo xtask plugins                          # build + validate all → dist/repo/
cargo xtask smoke asurascans "solo leveling" # try a plugin against the live site
cargo xtask smoke mangapill "solo leveling"  # recipes work the same way
```

`dist/repo/` is a complete plugin repository (`index.json`, `plugins/*.wasm`, `icons/`).
To test it on an emulator, serve it with `python -m http.server 8000 --directory dist/repo`,
then add `http://10.0.2.2:8000` in the app under *Plugins → Repositories*.

## The SDK

The plugin SDK lives in the app repository,
[TRMNL/NoctraReader](https://github.com/TRMNL/NoctraReader), and Cargo downloads it from
there. `Cargo.lock` pins the exact commit, so builds are reproducible. After the SDK
changes in the app repository, update the pin here and push:

```
cargo update
```

The app repository must stay public, or Cargo and the workflow can't download the SDK.

The **App compatibility** workflow checks ahead of that pin: daily and on every pull
request, it builds, tests and validates every plugin against the newest commit of the
app's `main` and `nightly` branches. A red `main` run means the next `cargo update`
breaks a plugin; a red `nightly` run is a warning that something will break once the
app's nightly features reach main (it doesn't block pull requests).

## Publishing

Every push to `main` runs the **Plugins** workflow. It runs the tests, builds and
validates every plugin, then force-pushes the result to the `repo` branch. Apps pick up
new plugins and higher versions from:

```
https://raw.githubusercontent.com/TRMNL/NoctraReaderPlugins/repo/index.json
```

In the app, `TRMNL/NoctraReaderPlugins` also works as a shorthand. To release a plugin
update, bump `version` in its `Cargo.toml` (or its recipe) and push.
