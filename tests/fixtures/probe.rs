// A native tool prints the PATH, arguments and selected installation. A fake
// mise only accepts the standard fallback. A separate "which" is a test failure.
use std::env;
fn main() {
    let exe = env::current_exe().unwrap();
    let args: Vec<_> = env::args().skip(1).collect();
    if exe.ends_with("mise.exe") {
        assert_eq!(args[0], "x");
        assert!(env::var_os("__MISE_SHIM_PATH").is_some());
        println!("fallback {args:?}");
        return;
    }
    assert!(env::var_os("__MISE_SHIM_PATH").is_none());
    if env::var_os("PROBE_PIPE").is_some() {
        use std::io::{self, Write};
        io::copy(&mut io::stdin(), &mut io::stdout()).unwrap();
        io::stdout().flush().unwrap();
        eprint!("probe-stderr");
        std::process::exit(27);
    }
    println!("{}", env::var("PATH").unwrap());
    println!("{args:?}");
    println!("{}", exe.display());
    std::process::exit(513);
}
