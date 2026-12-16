# Noctra plugins

Source plugins for Noctra, the Android manga reader. Each plugin is a small
Rust crate compiled to WebAssembly. The app downloads plugins from this repository's
`repo` branch and runs them in a sandbox.

| Plugin | Site | Language |
|---|---|---|
| `asurascans` | asurascans.com | English |

## Layout

```
plugins/<id>/        one crate per source (new folders are picked up automatically)
  xtask/             build tool: validates plugins with the app's own runtime
  PLUGINS.md         how to write a plugin
```

## Commands

Run these from the root of this repository. You need Rust with the `wasm32-unknown-unknown`
target installed (`rustup target add wasm32-unknown-unknown`).

```
cargo test                                   # parser unit tests (native)
cargo xtask plugins                          # build + validate all → dist/repo/
cargo xtask smoke asurascans "solo leveling" # try a plugin against the live site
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
update, bump `version` in its `Cargo.toml` and push.
