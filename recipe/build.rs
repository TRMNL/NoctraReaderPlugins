//! Embeds one recipe into the plugin. `cargo xtask plugins` sets
//! NOCTRA_RECIPE to each file in sources/ in turn; without it (tests, clippy)
//! the example recipe is used.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=NOCTRA_RECIPE");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let path = std::env::var_os("NOCTRA_RECIPE").map(PathBuf::from).unwrap_or_else(|| manifest.join("example.json"));
    println!("cargo:rerun-if-changed={}", path.display());
    let json = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading recipe {}: {e}", path.display()));
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("recipe.json");
    std::fs::write(out, json).unwrap();
}
