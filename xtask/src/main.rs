//! Plugin repository tasks. Run from the repository root:
//!
//! ```text
//! cargo xtask plugins                 build every plugin and recipe, validate, write dist/repo/
//! cargo xtask smoke <plugin> [query]  run a built plugin (or sources/<id>.json) against the live site
//! cargo xtask smoke <template> <site URL> [query]
//!                                     run a template plugin (madara, mangathemesia, zeistmanga, keyoapp, mangahub, wpcomics,
//!                                     mangabox, mangacatalog) against one site
//! ```
//!
//! For a template, `NOCTRA_SITE_OPTIONS` can hold the site's options as a JSON object,
//! as in sites/keiyoushi.json (`{"legacy": "true"}`).
//!
//! A plugin is either a Rust crate in plugins/<id>/ or a recipe in
//! sources/<id>.json, which is built by compiling the recipe/ engine with it.
//! A crate with `template = true` under `[package.metadata.noctra]` is a template:
//! one reader for every site built on a site theme, listed under `templates` in the
//! index. `sites/keiyoushi.json` (written by tools/keiyoushi_sites.py) says which
//! Keiyoushi extensions the templates can read; it is published when present.

use noctra_core::net::{DiskCache, Http};
use noctra_core::plugins::{LoadedPlugin, PluginRuntime};
use noctra_plugin_api::{
    ABI_VERSION, ChapterEntry, MangaDetails, MangaPage, PageEntry, RepoIndex, RepoPluginEntry, Request, SiteConfig,
    TemplateSites,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;

const REPO_NAME: &str = "Noctra plugins";
const USER_AGENT: &str =
    "Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Mobile Safari/537.36";

type Result<T, E = String> = std::result::Result<T, E>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("plugins") => build_plugins(),
        Some("smoke") => match (args.get(1), args.get(2)) {
            (Some(id), Some(site)) if site.starts_with("http") => {
                smoke(id, Some(site), args.get(3).map(String::as_str).unwrap_or("solo"))
            }
            (Some(id), query) => smoke(id, None, query.map(String::as_str).unwrap_or("solo")),
            (None, _) => {
                Err("usage: cargo xtask smoke <plugin-id | sources/file.json> [site URL] [search query]".into())
            }
        },
        _ => Err("usage: cargo xtask <plugins | smoke <plugin-id> [query]>".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask lives in the repository root").to_owned()
}

/// A tokio runtime plus a plugin sandbox wired to a real HTTP client.
struct Host {
    rt: tokio::runtime::Runtime,
    runtime: PluginRuntime,
    _cache: tempdir::TempDir,
}

impl Host {
    fn new() -> Result<Self> {
        let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
        let cache = tempdir::TempDir::new()?;
        let http = Arc::new(
            Http::new(USER_AGENT, DiskCache::new(cache.path()).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?,
        );
        let runtime = PluginRuntime::new(http, rt.handle().clone());
        Ok(Self { rt, runtime, _cache: cache })
    }

    /// Plugin calls block on network I/O, so they run on a blocking thread.
    fn blocking<T: Send + 'static>(&self, f: impl FnOnce(PluginRuntime) -> T + Send + 'static) -> T {
        let runtime = self.runtime.clone();
        self.rt.block_on(self.rt.spawn_blocking(move || f(runtime))).expect("plugin task panicked")
    }

    fn load(&self, wasm: Vec<u8>, site: Option<SiteConfig>) -> Result<Arc<LoadedPlugin>> {
        self.blocking(move |rt| rt.load_site(&wasm, site.as_ref())).map(Arc::new).map_err(|e| e.to_string())
    }

    fn call<T: serde::de::DeserializeOwned + Send + 'static>(&self, p: &Arc<LoadedPlugin>, req: Request) -> Result<T> {
        let p = p.clone();
        self.blocking(move |rt| rt.call::<T>(&p, &req)).map_err(|e| e.to_string())
    }
}

/// Builds every plugin in the workspace and returns the directory holding the .wasm files.
fn cargo_build_plugins() -> Result<PathBuf> {
    let root = root();
    let status = Command::new(env!("CARGO"))
        .args(["build", "--workspace", "--exclude", "noctra-recipe", "--release", "--target", "wasm32-unknown-unknown"])
        .arg("--manifest-path")
        .arg(root.join("Cargo.toml"))
        .env_remove("CARGO_TARGET_DIR")
        .status()
        .map_err(|e| format!("running cargo: {e}"))?;
    if !status.success() {
        return Err("plugin build failed".into());
    }
    Ok(root.join("target/wasm32-unknown-unknown/release"))
}

/// The recipe engine's template build: runs the recipes people make in the app.
const RECIPE_TEMPLATE: &str = "recipe/template.json";

/// Checks a recipe and builds the engine with it embedded; returns the .wasm bytes.
fn build_recipe(path: &Path) -> Result<Vec<u8>> {
    let name = path.display();
    let json = std::fs::read_to_string(path).map_err(|e| format!("{name}: {e}"))?;
    let recipe = noctra_recipe::format::Recipe::parse(&json).map_err(|e| format!("{name}: {e}"))?;
    let is_template = path == root().join(RECIPE_TEMPLATE);
    if !is_template && path.file_stem().and_then(|s| s.to_str()) != Some(recipe.id.as_str()) {
        return Err(format!("{name}: the file must be named {}.json, after its id", recipe.id));
    }
    let root = root();
    let path = std::fs::canonicalize(path).map_err(|e| format!("{name}: {e}"))?;
    let status = Command::new(env!("CARGO"))
        .args(["build", "--quiet", "-p", "noctra-recipe", "--release", "--target", "wasm32-unknown-unknown"])
        .arg("--manifest-path")
        .arg(root.join("Cargo.toml"))
        .env_remove("CARGO_TARGET_DIR")
        .env("NOCTRA_RECIPE", &path)
        .status()
        .map_err(|e| format!("running cargo: {e}"))?;
    if !status.success() {
        return Err(format!("{name}: build failed"));
    }
    let wasm = root.join("target/wasm32-unknown-unknown/release/noctra_recipe.wasm");
    std::fs::read(&wasm).map_err(|e| format!("{}: {e}", wasm.display()))
}

/// Recipes are the .json files in sources/.
fn recipes() -> Result<Vec<PathBuf>> {
    let dir = root().join("sources");
    let Ok(entries) = std::fs::read_dir(&dir) else { return Ok(Vec::new()) };
    let mut out: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    out.sort();
    Ok(out)
}

/// Plugin crates are the directories under plugins/ with a Cargo.toml.
fn plugin_crates() -> Result<Vec<(String, PathBuf)>> {
    let dir = root().join("plugins");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.join("Cargo.toml").is_file() {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            out.push((name, path));
        }
    }
    out.sort();
    Ok(out)
}

/// A site for trying a template plugin: `url`, or a placeholder for validation.
fn site_for(url: Option<&str>) -> SiteConfig {
    let base_url = url.unwrap_or("https://example.com").trim_end_matches('/').to_owned();
    let options = url
        .and_then(|_| std::env::var("NOCTRA_SITE_OPTIONS").ok())
        .map(|json| serde_json::from_str(&json).expect("NOCTRA_SITE_OPTIONS must be a JSON object of strings"))
        .unwrap_or_default();
    SiteConfig { id: "site".into(), name: base_url.clone(), base_url, lang: "en".into(), options, ..Default::default() }
}

fn is_template(crate_dir: &Path) -> bool {
    cargo_field(&crate_dir.join("Cargo.toml"), "template").as_deref() == Some("true")
}

fn cargo_field(manifest: &Path, field: &str) -> Option<String> {
    let text = std::fs::read_to_string(manifest).ok()?;
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == field).then(|| v.trim().trim_matches('"').to_owned())
    })
}

fn build_plugins() -> Result<()> {
    let wasm_dir = cargo_build_plugins()?;
    let out = root().join("dist/repo");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(out.join("plugins")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(out.join("icons")).map_err(|e| e.to_string())?;

    let host = Host::new()?;
    let mut index =
        RepoIndex { schema: 1, name: REPO_NAME.into(), plugins: Vec::new(), templates: Vec::new(), sites: None };

    /// What was built, its wasm, icon, description, and whether it is a template.
    type Built = (String, Vec<u8>, PathBuf, Option<String>, bool);
    let mut built: Vec<Built> = Vec::new();
    for (crate_name, crate_dir) in plugin_crates()? {
        let wasm_path = wasm_dir.join(format!("{}.wasm", crate_name.replace('-', "_")));
        let wasm = std::fs::read(&wasm_path).map_err(|e| format!("{}: {e}", wasm_path.display()))?;
        let description = cargo_field(&crate_dir.join("Cargo.toml"), "description");
        built.push((crate_name, wasm, crate_dir.join("icon.png"), description, is_template(&crate_dir)));
    }
    for path in recipes()? {
        let wasm = build_recipe(&path)?;
        let json = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let recipe = noctra_recipe::format::Recipe::parse(&json)?;
        let description = Some(recipe.description).filter(|d| !d.is_empty());
        built.push((path.display().to_string(), wasm, path.with_extension("png"), description, false));
    }
    // The recipe engine once more, as the template that runs plugins made in the app.
    {
        let path = root().join(RECIPE_TEMPLATE);
        let wasm = build_recipe(&path)?;
        let json = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let description = Some(noctra_recipe::format::Recipe::parse(&json)?.description);
        built.push((RECIPE_TEMPLATE.into(), wasm, root().join("recipe/icon.png"), description, true));
    }

    for (what, wasm, icon, description, template) in built {
        let plugin = host.load(wasm.clone(), None).map_err(|e| format!("{what}: {e}"))?;
        let info = &plugin.info;
        if template {
            // The app hands a template its site: check that it loads with one.
            host.load(wasm.clone(), Some(site_for(None))).map_err(|e| format!("{what} with a site: {e}"))?;
        }
        let id = info.id.clone();
        if index.plugins.iter().chain(&index.templates).any(|p| p.id == id) {
            return Err(format!("{what}: another plugin already uses the id {id}"));
        }

        let file = format!("plugins/{id}-{}.wasm", info.version);
        std::fs::write(out.join(&file), &wasm).map_err(|e| e.to_string())?;
        let icon = if icon.is_file() {
            let rel = format!("icons/{id}.png");
            std::fs::copy(&icon, out.join(&rel)).map_err(|e| e.to_string())?;
            Some(rel)
        } else {
            None
        };
        let sha256: String = Sha256::digest(&wasm).iter().map(|b| format!("{b:02x}")).collect();
        let kind = if template { " (template)" } else { "" };
        println!("  {id} {}{kind} ({} KiB, sha256 {}…)", info.version, wasm.len() / 1024, &sha256[..12]);

        let entry = RepoPluginEntry {
            id: id.clone(),
            name: info.name.clone(),
            version: info.version.clone(),
            abi: ABI_VERSION,
            lang: info.lang.clone(),
            nsfw: info.nsfw,
            base_url: if template { String::new() } else { info.base_url.clone() },
            description,
            file,
            icon,
            sha256,
        };
        if template { index.templates.push(entry) } else { index.plugins.push(entry) }
    }

    // Which sites of Keiyoushi's list the templates read, when the list was generated.
    let sites_file = root().join("sites/keiyoushi.json");
    if sites_file.is_file() {
        let json = std::fs::read_to_string(&sites_file).map_err(|e| e.to_string())?;
        let sites: TemplateSites = serde_json::from_str(&json).map_err(|e| format!("{}: {e}", sites_file.display()))?;
        if let Some((package, site)) =
            sites.sites.iter().find(|(_, s)| !index.templates.iter().any(|t| t.id == s.template))
        {
            return Err(format!(
                "{}: {package} needs template '{}', which isn't built",
                sites_file.display(),
                site.template
            ));
        }
        std::fs::create_dir_all(out.join("sites")).map_err(|e| e.to_string())?;
        std::fs::write(out.join("sites/keiyoushi.json"), json).map_err(|e| e.to_string())?;
        index.sites = Some("sites/keiyoushi.json".into());
        println!("  {} Keiyoushi sites readable with templates", sites.sites.len());
    }

    let json = serde_json::to_string_pretty(&index).map_err(|e| e.to_string())?;
    std::fs::write(out.join("index.json"), json).map_err(|e| e.to_string())?;
    println!("wrote {} plugin(s) and {} template(s) to {}", index.plugins.len(), index.templates.len(), out.display());
    Ok(())
}

fn smoke(plugin: &str, site: Option<&str>, query: &str) -> Result<()> {
    let recipe = if plugin.ends_with(".json") {
        Some(PathBuf::from(plugin))
    } else {
        Some(root().join("sources").join(format!("{plugin}.json"))).filter(|p| p.is_file())
    };
    let wasm = match recipe {
        Some(path) => build_recipe(&path)?,
        None => {
            let wasm_dir = cargo_build_plugins()?;
            std::fs::read(wasm_dir.join(format!("{}.wasm", plugin.replace('-', "_")))).map_err(|e| e.to_string())?
        }
    };
    let host = Host::new()?;
    let p = host.load(wasm, site.map(|url| site_for(Some(url))))?;
    println!("loaded {} {} ({})", p.info.name, p.info.version, p.info.base_url);

    let popular: MangaPage = host.call(&p, Request::Popular { page: 1 })?;
    println!("popular: {} items, has_next={}", popular.items.len(), popular.has_next);
    for m in popular.items.iter().take(3) {
        println!("  - {} [{}]", m.title, m.key);
    }

    let search: MangaPage =
        host.call(&p, Request::Search { query: query.into(), page: 1, filters: Default::default() })?;
    println!("search '{query}': {} items", search.items.len());

    match host.call::<Vec<noctra_plugin_api::Filter>>(&p, Request::Filters) {
        Ok(filters) => {
            let names: Vec<String> = filters
                .iter()
                .map(|f| match f {
                    noctra_plugin_api::Filter::Select { name, options, .. }
                    | noctra_plugin_api::Filter::Multi { name, options, .. } => format!("{name} ({})", options.len()),
                    noctra_plugin_api::Filter::Text { name, .. } => name.clone(),
                })
                .collect();
            println!("filters: {}", names.join(", "));
        }
        Err(e) => println!("filters: none ({e})"),
    }

    let Some(first) = search.items.first().or(popular.items.first()) else {
        return Err("no manga returned".into());
    };
    let report = |what: &str, e: String| {
        if e.contains("challenge") {
            println!(
                "{what}: blocked by an anti-bot challenge (expected outside the app; the app solves it in a WebView)"
            );
            Ok(())
        } else {
            Err(format!("{what}: {e}"))
        }
    };

    match host.call::<MangaDetails>(&p, Request::Details { key: first.key.clone() }) {
        Ok(d) => println!("details: '{}' status={:?} genres={:?}", d.title, d.status, d.genres),
        Err(e) => report("details", e)?,
    }
    match host.call::<Vec<ChapterEntry>>(&p, Request::Chapters { key: first.key.clone() }) {
        Ok(ch) => {
            println!("chapters: {}", ch.len());
            if let Some(c) = ch.first() {
                println!("  newest: {:?} #{:?}", c.title, c.number);
                match host.call::<Vec<PageEntry>>(&p, Request::Pages { chapter_key: c.key.clone() }) {
                    Ok(pages) => println!("pages: {} (first: {})", pages.len(), pages.first().map_or("-", |p| &p.url)),
                    Err(e) => report("pages", e)?,
                }
            }
        }
        Err(e) => report("chapters", e)?,
    }
    Ok(())
}

/// Minimal temp dir so xtask needs no extra dependency.
mod tempdir {
    use std::path::{Path, PathBuf};

    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new() -> Result<Self, String> {
            let path = std::env::temp_dir().join(format!("noctra-xtask-{}", std::process::id()));
            std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            Ok(Self(path))
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
