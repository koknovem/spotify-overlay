use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let candidates = [
        manifest.join("../.env.share"),
        manifest.join("../.env"),
    ];
    let mut values = std::collections::HashMap::new();
    for path in candidates {
        if let Ok(raw) = fs::read_to_string(&path) {
            for line in raw.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((key, value)) = line.split_once('=') {
                    values.entry(key.trim().to_string()).or_insert(value.trim().to_string());
                }
            }
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }

    for key in ["SPOTIFY_CLIENT_ID", "SPOTIFY_CLIENT_SECRET"] {
        if let Some(value) = values.get(key) {
            println!("cargo:rustc-env={key}={value}");
        }
    }
}
