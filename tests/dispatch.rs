#![cfg(windows)]

use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn actual_launcher_refreshes_and_preserves_args_exit_code_and_only_one_bin_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("test space");
    let bin = dir.join("installs/ripgrep/1/bin/rg.exe");
    let child = dir.join("project/subdir");
    let config = dir.join("config.toml");
    let shim = dir.join("rg.exe");
    fs::create_dir_all(bin.parent().unwrap()).unwrap();
    fs::create_dir_all(&child).unwrap();
    // Build a real child process without relying on an installed mise or any network.
    let probe = dir.join("mise.exe");
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    assert!(
        Command::new(rustc)
            .args(["--edition=2024", "tests/fixtures/probe.rs", "-o"])
            .arg(&probe)
            .status()
            .unwrap()
            .success()
    );
    fs::copy(&probe, &bin).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_mise-shim"), &shim).unwrap();
    fs::write(&config, "[tools]\nripgrep='1'").unwrap();

    let launch = |cwd: &Path, shim: &Path, bin: &Path| {
        let mut cmd = Command::new(shim);
        cmd.env_clear()
            .env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
            .env("USERPROFILE", &dir)
            .env("LOCALAPPDATA", dir.join("local"))
            .env("MISE_CEILING_PATHS", tmp.path())
            .env("MISE_DATA_DIR", &dir)
            .env("MISE_GLOBAL_CONFIG_FILE", &config)
            .env("MISE_SYSTEM_CONFIG_DIR", dir.join("system"))
            .env("MISE_SHIM_DEBUG", "1")
            .env("PROBE_BINARY", bin)
            .env("PATH", &dir)
            .current_dir(cwd)
            .args(["two words", "", "🚀", "a\"b", "end\\"]);
        cmd
    };
    let invoke = |cwd: &Path| launch(cwd, &shim, &bin);
    let check = |cmd: &mut Command, event: &str| {
        let result = cmd.output().unwrap();
        let log = String::from_utf8_lossy(&result.stderr);
        assert!(log.contains(&format!("mise-shim: {event}:")), "{log}");
        assert_eq!(result.status.code(), Some(513), "{log}");
        let stdout = String::from_utf8(result.stdout).unwrap();
        let mut lines = stdout.lines();
        assert_eq!(
            lines.next().unwrap(),
            format!("{};{}", bin.parent().unwrap().display(), dir.display())
        );
        assert_eq!(
            lines.next().unwrap(),
            r#"["two words", "", "🚀", "a\"b", "end\\"]"#
        );
    };
    check(invoke(&dir).env("PROBE_WARN", "yes"), "miss");
    check(invoke(&dir).env("PROBE_DENY_LOOKUP", "1"), "hit");
    check(&mut invoke(&child), "miss");
    check(&mut invoke(&child), "hit");
    let project = child.parent().unwrap().join("mise.toml");
    fs::write(&project, "[tools]\nripgrep='latest'").unwrap();
    check(&mut invoke(&child), "miss");
    check(&mut invoke(&child), "hit");
    check(invoke(&child).env("MISE_RIPGREP_VERSION", "1"), "miss");
    check(invoke(&child).env("MISE_ENV", "stage"), "miss");
    fs::write(&config, "[tools]\nripgrep='latest'").unwrap();
    check(&mut invoke(&child), "miss");
    fs::remove_file(&project).unwrap();
    check(&mut invoke(&child), "miss");

    // An arbitrary new binary, including one provided by a differently named
    // package, needs no entry in the launcher. Exclusions apply even on hits.
    let other_bin = bin.with_file_name("new-cli.exe");
    let other_shim = shim.with_file_name("new-cli.exe");
    fs::copy(&probe, &other_bin).unwrap();
    fs::copy(&shim, &other_shim).unwrap();
    let other = || launch(&child, &other_shim, &other_bin);
    check(&mut other(), "miss");
    check(other().env("PROBE_DENY_LOOKUP", "1"), "hit");
    for exclude in ["NEW-CLI.exe", "foo, RipGrep"] {
        let result = other().env("MISE_SHIM_EXCLUDE", exclude).output().unwrap();
        assert!(
            String::from_utf8_lossy(&result.stdout)
                .starts_with(r#"fallback ["x", "--", "new-cli","#)
        );
        assert!(!String::from_utf8_lossy(&result.stderr).contains("miss:"));
    }
    check(&mut other(), "hit");
    check(&mut invoke(&child), "hit");
    fs::write(&config, "[env]\nRIPGREP_CONFIG_PATH='custom'").unwrap();
    let result = other().output().unwrap();
    assert!(String::from_utf8_lossy(&result.stdout).starts_with("fallback "));

    let fallback = invoke(&dir).env("MISE_SHIM_FAST", "0").output().unwrap();
    assert!(String::from_utf8_lossy(&fallback.stdout).starts_with(r#"fallback ["x", "--", "rg","#));
    let recursive = invoke(&dir)
        .env("__MISE_SHIM_PATH", &shim)
        .output()
        .unwrap();
    assert!(!recursive.status.success());
    assert!(String::from_utf8_lossy(&recursive.stderr).contains("recursive"));
    let bytes = fs::read(&shim).unwrap();
    for tag in [
        "mise generated native shim v1\n",
        "mise-shim-version:2026.12.21\n",
    ] {
        assert!(bytes.windows(tag.len()).any(|b| b == tag.as_bytes()));
    }
}
