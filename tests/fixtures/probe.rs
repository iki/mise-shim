// Run under two names. The fake resolver reports a controlled installation,
// and the child reports what the real launcher passed to it.
use std::{env, fs, path::PathBuf};
fn main() {
    let exe = env::current_exe().unwrap();
    let args: Vec<_> = env::args().skip(1).collect();
    if exe.ends_with("mise.exe") {
        if args[0] == "which" {
            let bin = PathBuf::from(env::var_os("PROBE_BINARY").unwrap());
            if env::var_os("PROBE_DENY_LOOKUP").is_some() {
                std::process::exit(55)
            }
            if env::var_os("PROBE_WARN").is_some() {
                eprintln!("mise WARN  No versions found for test-unix")
            }
            assert_eq!(args[1], bin.file_stem().unwrap().to_str().unwrap());
            println!("{}", bin.display());
        } else {
            assert!(env::var_os("__MISE_SHIM_PATH").is_some());
            println!("fallback {args:?}");
        }
        return;
    }
    assert!(fs::metadata(&exe).is_ok());
    println!("{}", env::var("PATH").unwrap());
    println!("{args:?}");
    assert!(env::var_os("__MISE_SHIM_PATH").is_none());
    assert!(env::var_os("MISE_SHIM_LOOKUP").is_none());
    std::process::exit(513);
}
