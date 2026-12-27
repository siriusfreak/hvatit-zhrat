//! Embeds every SVG of `assets/icons` with `include_bytes!`: `$OUT_DIR/icons.rs` holds a table sorted by path,
//! which `assets.rs` searches. A new icon is a new file; nothing else to register.
use std::{env, fmt::Write as _, fs, path::PathBuf};

fn main() {
    let dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("assets/icons");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut names: Vec<String> = fs::read_dir(&dir)
        .expect("assets/icons")
        .map(|e| e.expect("icon entry").path())
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("svg"))
        .map(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .expect("UTF-8 icon name")
                .to_string()
        })
        .collect();
    names.sort();
    let mut out = String::from(
        "/// `(\"icons/<name>.svg\", bytes)`, sorted by path.\npub(crate) static ICONS: &[(&str, &[u8])] = &[\n",
    );
    for name in &names {
        assert!(
            name.trim_end_matches(".svg")
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
            "icon file names are lower-case kebab: {name}"
        );
        let path = dir.join(name);
        writeln!(
            out,
            "    (\"icons/{name}\", include_bytes!({:?})),",
            path.display().to_string()
        )
        .expect("write");
    }
    out.push_str("];\n");
    let dest = PathBuf::from(env::var_os("OUT_DIR").expect("out dir")).join("icons.rs");
    fs::write(dest, out).expect("write icons.rs");
}
