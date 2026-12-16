//! Plugin repository tasks. Run from the repository root:
//!
//! ```text
//! cargo xtask plugins                 build every plugin, validate it, write dist/repo/
//! cargo xtask smoke <plugin> [query]  run a built plugin against the live site
//! ```

use noctra_core::net::{DiskCache, Http};
use noctra_core::plugins::{LoadedPlugin, PluginRuntime};
use noctra_plugin_api::{
    ABI_VERSION, ChapterEntry, MangaDetails, MangaPage, PageEntry, RepoIndex, RepoPluginEntry, Request,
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
        Some("smoke") => match args.get(1) {
            Some(id) => smoke(id, args.get(2).map(String::as_str).unwrap_or("solo")),
            None => Err("usage: cargo xtask smoke <plugin-id> [search query]".into()),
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

    fn load(&self, wasm: Vec<u8>) -> Result<Arc<LoadedPlugin>> {
        self.blocking(move |rt| rt.load(&wasm)).map(Arc::new).map_err(|e| e.to_string())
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
        .args(["build", "--workspace", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(root.join("Cargo.toml"))
        .env_remove("CARGO_TARGET_DIR")
        .status()
        .map_err(|e| format!("running cargo: {e}"))?;
    if !status.success() {
        return Err("plugin build failed".into());
    }
    Ok(root.join("target/wasm32-unknown-unknown/release"))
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
    let mut index = RepoIndex { schema: 1, name: REPO_NAME.into(), plugins: Vec::new() };

    for (crate_name, crate_dir) in plugin_crates()? {
        let wasm_path = wasm_dir.join(format!("{}.wasm", crate_name.replace('-', "_")));
        let wasm = std::fs::read(&wasm_path).map_err(|e| format!("{}: {e}", wasm_path.display()))?;
        let plugin = host.load(wasm.clone()).map_err(|e| format!("{crate_name}: {e}"))?;
        let info = &plugin.info;

        let file = format!("plugins/{}-{}.wasm", info.id, info.version);
        std::fs::write(out.join(&file), &wasm).map_err(|e| e.to_string())?;
        let icon = crate_dir.join("icon.png");
        let icon = if icon.is_file() {
            let rel = format!("icons/{}.png", info.id);
            std::fs::copy(&icon, out.join(&rel)).map_err(|e| e.to_string())?;
            Some(rel)
        } else {
            None
        };
        let sha256: String = Sha256::digest(&wasm).iter().map(|b| format!("{b:02x}")).collect();
        println!("  {} {} ({} KiB, sha256 {}…)", info.id, info.version, wasm.len() / 1024, &sha256[..12]);

        index.plugins.push(RepoPluginEntry {
            id: info.id.clone(),
            name: info.name.clone(),
            version: info.version.clone(),
            abi: ABI_VERSION,
            lang: info.lang.clone(),
            nsfw: info.nsfw,
            base_url: info.base_url.clone(),
            description: cargo_field(&crate_dir.join("Cargo.toml"), "description"),
            file,
            icon,
            sha256,
        });
    }

    let json = serde_json::to_string_pretty(&index).map_err(|e| e.to_string())?;
    std::fs::write(out.join("index.json"), json).map_err(|e| e.to_string())?;
    println!("wrote {} plugin(s) to {}", index.plugins.len(), out.display());
    Ok(())
}

fn smoke(plugin_id: &str, query: &str) -> Result<()> {
    let wasm_dir = cargo_build_plugins()?;
    let wasm =
        std::fs::read(wasm_dir.join(format!("{}.wasm", plugin_id.replace('-', "_")))).map_err(|e| e.to_string())?;
    let host = Host::new()?;
    let p = host.load(wasm)?;
    println!("loaded {} {} ({})", p.info.name, p.info.version, p.info.base_url);

    let popular: MangaPage = host.call(&p, Request::Popular { page: 1 })?;
    println!("popular: {} items, has_next={}", popular.items.len(), popular.has_next);
    for m in popular.items.iter().take(3) {
        println!("  - {} [{}]", m.title, m.key);
    }

    let search: MangaPage = host.call(&p, Request::Search { query: query.into(), page: 1 })?;
    println!("search '{query}': {} items", search.items.len());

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
