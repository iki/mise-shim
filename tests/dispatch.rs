#![cfg(windows)]
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

#[test]
fn launch_with_no_mise_or_cache_and_respect_project_selection() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("test space");
    let child = dir.join("project/subdir");
    let project = child.parent().unwrap();
    let config = dir.join("config.toml");
    let local = dir.join("local");
    let installs = dir.join("installs");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir_all(local.join("mise-shim")).unwrap();
    let probe = dir.join("probe.exe");
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    assert!(
        Command::new(rustc)
            .args(["--edition=2024", "tests/fixtures/probe.rs", "-o"])
            .arg(&probe)
            .status()
            .unwrap()
            .success()
    );
    let artifact = std::env::var_os("MISE_SHIM_TEST_BINARY")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_mise-shim").into());
    let launcher = Path::new(&artifact);
    let bytes = fs::read(launcher).unwrap();
    for tag in [
        "mise generated native shim v1\n",
        "mise-shim-version:2026.12.21\n",
    ] {
        assert!(bytes.windows(tag.len()).any(|b| b == tag.as_bytes()));
    }
    let mut index = format!("{}\n", installs.display());
    for name in ["rg", "new-cli", "node"] {
        let pkg = if name == "node" { "node" } else { "ripgrep" };
        fs::copy(launcher, dir.join(format!("{name}.exe"))).unwrap();
        index.push_str(&format!("{name}\t{pkg}\tbin/{name}.exe\n"));
        for version in ["1", "2", "3"] {
            let bin = installs.join(pkg).join(version).join("bin");
            fs::create_dir_all(&bin).unwrap();
            fs::copy(&probe, bin.join(format!("{name}.exe"))).unwrap();
        }
    }
    fs::write(local.join("mise-shim/commands.tsv"), index).unwrap();
    fs::write(
        &config,
        "[tools]\nripgrep='1'\nnode='1'\n[settings]\nidiomatic_version_file_enable_tools=['node']",
    )
    .unwrap();
    let run = |cmd: &str, cwd: &Path| {
        let mut c = Command::new(dir.join(format!("{cmd}.exe")));
        c.env_clear()
            .env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
            .env("USERPROFILE", &dir)
            .env("LOCALAPPDATA", &local)
            .env("MISE_CEILING_PATHS", tmp.path())
            .env("MISE_DATA_DIR", &dir)
            .env("MISE_GLOBAL_CONFIG_FILE", &config)
            .env("MISE_SYSTEM_CONFIG_DIR", dir.join("system"))
            .env("MISE_TRUSTED_CONFIG_PATHS", &dir)
            .env("MISE_SHIM_DEBUG", "1")
            .env("PATH", &dir)
            .current_dir(cwd)
            .args(["two words", "", "🚀", "a\"b", "end\\"]);
        c
    };
    let check = |cmd: &mut Command, pkg: &str, version: &str| {
        let result = cmd.output().unwrap();
        let log = String::from_utf8_lossy(&result.stderr);
        assert!(log.contains("mise-shim: local:"), "{log}");
        assert_eq!(result.status.code(), Some(513), "{log}");
        let stdout = String::from_utf8(result.stdout).unwrap();
        let mut lines = stdout.lines();
        let bin = installs.join(pkg).join(version).join("bin");
        assert_eq!(
            lines.next().unwrap(),
            format!("{};{}", bin.display(), dir.display())
        );
        assert_eq!(
            lines.next().unwrap(),
            r#"["two words", "", "🚀", "a\"b", "end\\"]"#
        );
        assert!(Path::new(lines.next().unwrap()).starts_with(bin));
    };
    // PATH contains no mise.exe until all native selection tests have finished.
    check(&mut run("rg", &dir), "ripgrep", "1");
    fs::write(project.join(".tool-versions"), "ripgrep 2\n").unwrap();
    check(&mut run("new-cli", &child), "ripgrep", "2");
    fs::write(project.join("mise.toml"), "[tools]\nripgrep={version='3'}").unwrap();
    check(&mut run("rg", &child), "ripgrep", "3");
    fs::write(project.join("mise.dev.toml"), "[tools]\nripgrep='2'").unwrap();
    check(run("rg", &child).env("MISE_ENV", "dev"), "ripgrep", "2");
    fs::write(project.join(".mise.local.toml"), "[tools]\nripgrep='1'").unwrap();
    check(run("rg", &child).env("MISE_ENV", "dev"), "ripgrep", "1");
    check(
        run("rg", &child).env("MISE_RIPGREP_VERSION", "2"),
        "ripgrep",
        "2",
    );
    fs::remove_file(project.join(".mise.local.toml")).unwrap();
    check(&mut run("rg", &child), "ripgrep", "3");
    fs::write(child.join("mise.toml"), "[tools]\nripgrep='2'").unwrap();
    check(&mut run("rg", &child), "ripgrep", "2");
    fs::write(project.join(".nvmrc"), "v2\n").unwrap();
    check(&mut run("node", &child), "node", "2");
    fs::write(project.join(".nvmrc"), "3\n").unwrap();
    check(&mut run("node", &child), "node", "3");
    check(&mut run("node", &dir), "node", "1");
    fs::write(&config, "[tools]\nripgrep='3'").unwrap();
    check(&mut run("rg", &dir), "ripgrep", "3");

    // Exercise every redirected stream through the ordinary Win32 path.
    let mut pipe = run("rg", &child);
    let mut process = pipe
        .env("PROBE_PIPE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    process
        .stdin
        .take()
        .unwrap()
        .write_all(b"stdin\0\xff")
        .unwrap();
    let output = process.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(27));
    assert_eq!(output.stdout, b"stdin\0\xff");
    assert!(output.stderr.ends_with(b"probe-stderr"));

    fs::copy(&probe, dir.join("mise.exe")).unwrap();
    let fallback = |cmd: &mut Command| {
        let result = cmd.output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            String::from_utf8_lossy(&result.stdout).starts_with(r#"fallback ["x", "--", "rg","#)
        );
    };
    for exclude in ["RG.exe", "foo, RipGrep"] {
        fallback(run("rg", &child).env("MISE_SHIM_EXCLUDE", exclude));
    }
    fallback(run("rg", &child).env("MISE_SHIM_FAST", "0"));
    fallback(run("rg", &child).env_remove("MISE_TRUSTED_CONFIG_PATHS"));
    fallback(run("rg", &child).env("MISE_RIPGREP_VERSION", "missing"));
    fs::write(project.join("mise.lock"), "").unwrap();
    fallback(&mut run("rg", &child));
    let recursive = run("rg", &dir)
        .env("__MISE_SHIM_PATH", dir.join("rg.exe"))
        .output()
        .unwrap();
    assert!(!recursive.status.success());
    assert!(String::from_utf8_lossy(&recursive.stderr).contains("recursive"));
}

#[test]
#[ignore = "set MISE_SHIM_TEST_NODE to the absolute path of a real Node executable"]
fn node_fork_preserves_ipc_and_task_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let node = std::env::var_os("MISE_SHIM_TEST_NODE").expect("set MISE_SHIM_TEST_NODE");
    let launcher = std::env::var_os("MISE_SHIM_TEST_BINARY")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_mise-shim").into());
    let stub = dir.path().join("ipc-test");
    fs::copy(launcher, stub.with_extension("exe")).unwrap();
    let program = node.to_str().unwrap().replace('\'', r"'\''");
    fs::write(
        &stub,
        format!("#!/bin/sh\n# generated by mise task-stubs\nexec '{program}' run echo \"$@\"\n"),
    )
    .unwrap();
    fs::write(
        dir.path().join("run"),
        r#"
        process.send(process.argv.slice(2), () => process.disconnect());
    "#,
    )
    .unwrap();
    let result = Command::new(node)
        .current_dir(dir.path())
        .env("PATH", dir.path())
        .args([
            "-e",
            r#"
            const { fork } = require('node:child_process');
            const assert = require('node:assert/strict');
            const child = fork('entry', ['two words'], {
                execPath: require('node:path').resolve('ipc-test.exe'), timeout: 5000,
            });
            let message;
            child.on('message', data => message = data);
            child.on('close', code => {
                assert.equal(code, 0);
                assert.deepEqual(message, ['echo', 'entry', 'two words']);
            });
        "#,
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
