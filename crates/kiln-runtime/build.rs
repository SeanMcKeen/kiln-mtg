//! Identify executable inputs, including uncommitted source changes. No Git
//! working tree mutation, timestamps or machine-specific absolute paths.
use sha2::{Digest, Sha256};
use std::{env, fs, path::Path, process::Command};
fn visit(root: &Path, path: &Path, hash: &mut Sha256) {
    println!("cargo:rerun-if-changed={}", path.display());
    if path.is_dir() {
        let mut entries: Vec<_> = fs::read_dir(path)
            .expect("source directory")
            .map(|e| e.expect("source entry").path())
            .collect();
        entries.sort();
        for entry in entries {
            visit(root, &entry, hash);
        }
    } else {
        let bytes = fs::read(path).expect("build input");
        hash.update(
            path.strip_prefix(root)
                .expect("relative source")
                .to_string_lossy()
                .as_bytes(),
        );
        hash.update([0]);
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
}
fn main() {
    let manifest = env::var("CARGO_MANIFEST_DIR").expect("manifest");
    let root = Path::new(&manifest).join("../..");
    let mut hash = Sha256::new();
    for name in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"] {
        let p = root.join(name);
        if p.exists() {
            visit(&root, &p, &mut hash);
        }
    }
    let mut crates: Vec<_> = fs::read_dir(root.join("crates"))
        .expect("crates")
        .map(|e| e.expect("crate").path())
        .collect();
    crates.sort();
    for dir in crates {
        for name in ["Cargo.toml", "build.rs", "src"] {
            let p = dir.join(name);
            if p.exists() {
                visit(&root, &p, &mut hash);
            }
        }
    }
    for key in [
        "TARGET",
        "PROFILE",
        "OPT_LEVEL",
        "DEBUG",
        "CARGO_ENCODED_RUSTFLAGS",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
        hash.update(key.as_bytes());
        hash.update(env::var(key).unwrap_or_default().as_bytes());
        hash.update([0]);
    }
    let rustc = Command::new(env::var("RUSTC").expect("rustc"))
        .args(["--version", "--verbose"])
        .output()
        .expect("compiler identity");
    assert!(rustc.status.success());
    hash.update(rustc.stdout);
    println!("cargo:rustc-env=KILN_BUILD_ID={:x}", hash.finalize());
}
