use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=BINROOT");
    println!("cargo:rerun-if-env-changed=MISE_SHIM_DLL");
    if env::var_os("CARGO_FEATURE_TINY").is_none() {
        return;
    }
    let path = env::var_os("MISE_SHIM_DLL")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("BINROOT").expect("set BINROOT for the small launcher"))
                .join("mise_shim_core.dll")
        });
    assert!(path.is_absolute(), "use an absolute DLL path");
    let wide: Vec<_> = path
        .to_str()
        .expect("Unicode DLL path")
        .encode_utf16()
        .chain([0])
        .collect();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(
        out.join("core_path.rs"),
        format!("static CORE: &[u16] = &{wide:?};"),
    )
    .unwrap();
    println!("cargo:rustc-link-arg-bin=mise-shim=/ENTRY:shim_start");
    println!("cargo:rustc-link-arg-bin=mise-shim=/SUBSYSTEM:CONSOLE");
}
