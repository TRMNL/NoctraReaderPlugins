# Noctra plugins

Source plugins for Noctra, the Android manga reader. Each plugin is a small
Rust crate compiled to WebAssembly. The app downloads plugins from this repository's
`repo` branch and runs them in a sandbox.

| Plugin | Site | Language |
|---|---|---|
| `asurascans` | asurascans.com | English |

## Layout

The plugin SDK lives in the app repository, so clone both repositories into the same folder:

```
some-folder/
  noctra/            app, core and plugin SDK
  noctra-plugins/    this repository
```

```
noctra-plugins/
  plugins/<id>/      one crate per source (new folders are picked up automatically)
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

## Publishing

Every push to `main` runs the **Plugins** workflow. It checks out the app repository
(`<owner>/noctra`) for the SDK, runs the tests, builds and validates every plugin, then
force-pushes the result to the `repo` branch. Apps pick up new plugins and higher
versions from:

```
https://raw.githubusercontent.com/<owner>/noctra-plugins/repo/index.json
```

In the app, `<owner>/noctra-plugins` also works as a shorthand. To release a plugin
update, bump `version` in its `Cargo.toml` and push. After a change to the SDK in the
app repository, run the workflow by hand from the Actions tab.

If the app repository is private, give the workflow read access to it. Create a
fine-grained token with *Contents: read* on that repository and save it as the
`APP_REPO_TOKEN` secret.
