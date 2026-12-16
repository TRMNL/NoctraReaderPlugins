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
| `mangapill` | mangapill.com | English | Recipe |
| `kingofshojo` | kingofshojo.com | English | Recipe (MangaThemesia) |
| `mangaread` | mangaread.org | English | Recipe (Madara) |
| `mangakatana` | mangakatana.com | English | Recipe |

## Layout

```
sources/<id>.json    one recipe per source (new files are picked up automatically)
plugins/<id>/        one Rust crate per source (new folders are picked up automatically)
  recipe/            the engine that turns a recipe into a plugin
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

## Publishing

Every push to `main` runs the **Plugins** workflow. It runs the tests, builds and
validates every plugin, then force-pushes the result to the `repo` branch. Apps pick up
new plugins and higher versions from:

```
https://raw.githubusercontent.com/TRMNL/NoctraReaderPlugins/repo/index.json
```

In the app, `TRMNL/NoctraReaderPlugins` also works as a shorthand. To release a plugin
update, bump `version` in its `Cargo.toml` (or its recipe) and push.
