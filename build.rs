use std::{env, fmt::Write, fs, path::Path};
fn main() {
    println!("cargo:rerun-if-changed=assets");
    let root = env::var("CARGO_MANIFEST_DIR").unwrap();
    let mut out = String::new();
    for set in ["a2", "a4", "p3", "mx", "case", "head"] {
        let mut f: Vec<String> = fs::read_dir(Path::new(&root).join("assets/art")).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(set) && n.ends_with(".webp")).collect()).unwrap_or_default();
        f.sort();
        writeln!(out, "pub static {}: &[&[u8]] = &[", set.to_uppercase()).unwrap();
        for n in f { writeln!(out, "include_bytes!({:?}),", Path::new(&root).join("assets/art").join(n)).unwrap(); }
        out.push_str("];\n");
    }
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("art.rs"), out).unwrap();
    if env::var("CARGO_CFG_WINDOWS").is_ok() { let _ = embed_resource::compile("assets/app.rc", embed_resource::NONE); }
}
