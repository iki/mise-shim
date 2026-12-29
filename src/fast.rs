//! Fast dispatch by default for native executables. Only mise decides which version wins.
use crate::inputs::{self, Inputs};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Duration;

// Exclusions match both the command and the package providing it. Rustup
// proxies can be outside the installs tree. Keep the proxies here to skip
// the extra resolver process. Java, Go and Python need mise's runtime env.
const STANDARD: &[&str] = &[
    "mise",
    "mise-shim",
    "rust",
    "cargo",
    "cargo-clippy",
    "cargo-fmt",
    "cargo-miri",
    "clippy-driver",
    "rls",
    "rust-analyzer",
    "rust-gdb",
    "rust-gdbgui",
    "rust-lldb",
    "rustc",
    "rustdoc",
    "rustfmt",
    "rustup",
    "java",
    "go",
    "gofmt",
    "python",
    "python3",
    "pythonw",
    "pip",
    "pip3",
    // Common script entry points need mise's interpreter and quoting rules.
    "npm",
    "npx",
    "gcloud",
    "gsutil",
    "bq",
];

fn excluded(name: &str, extra: &str) -> bool {
    STANDARD
        .iter()
        .copied()
        .chain(extra.split([',', ';']).map(str::trim))
        .any(|item| {
            item.eq_ignore_ascii_case(name)
                || item.rsplit_once('.').is_some_and(|(stem, ext)| {
                    ext.eq_ignore_ascii_case("exe") && stem.eq_ignore_ascii_case(name)
                })
        })
}

fn debug(message: &str, path: &Path) {
    if env::var_os("MISE_SHIM_DEBUG").is_some() {
        eprintln!("mise-shim: {message}: {}", path.display());
    }
}

fn mise_binary() -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("mise.exe"))
        .find(|bin| bin.is_file())
}

// Keep the exact path reported by mise. A command may come from any package,
// and different commands from the same package need independent cache keys.
struct Selection {
    entry: PathBuf,
    provider: PathBuf,
    version: PathBuf,
}

impl Selection {
    fn new(root: &Path, name: &str, entry: PathBuf) -> Option<Self> {
        if !entry.is_absolute() {
            return None;
        }
        let relative = entry.strip_prefix(root).ok()?;
        if !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
            || relative.iter().any(|part| {
                part.eq_ignore_ascii_case("shims") || part.eq_ignore_ascii_case(".shims")
            })
        {
            return None;
        }
        let mut parts = relative.iter();
        let package = parts.next()?;
        if package.to_str()?.starts_with('.') {
            return None;
        }
        let provider = root.join(package);
        let version = provider.join(parts.next()?);
        parts.next()?;
        let file = entry.file_name()?;
        if !file.eq_ignore_ascii_case(name) && !entry.file_stem()?.eq_ignore_ascii_case(name) {
            return None;
        }
        if !entry.is_file() {
            return None;
        }
        Some(Self {
            entry,
            provider,
            version,
        })
    }

    fn digest(&self, state: &Inputs) -> Option<String> {
        state.selection_digest(&self.provider, &self.entry)
    }

    fn executable(&self, state: &Inputs, extra: &str) -> Option<PathBuf> {
        let package = self.provider.file_name()?.to_str()?;
        if excluded(package, extra)
            || !state.supports(package)
            || !self.entry.extension()?.eq_ignore_ascii_case("exe")
        {
            return None;
        }
        let install = self.version.canonicalize().ok()?;
        let real_root = self.provider.canonicalize().ok()?;
        if !real_root.starts_with(self.provider.parent()?.canonicalize().ok()?)
            || !install.starts_with(real_root)
        {
            return None;
        }
        let real = self.entry.canonicalize().ok()?;
        if !real.starts_with(&install)
            || !real.extension()?.eq_ignore_ascii_case("exe")
            || real.iter().any(|part| {
                part.eq_ignore_ascii_case("shims") || part.eq_ignore_ascii_case(".shims")
            })
        {
            return None;
        }
        // Filtered Windows entries are copies. Resolve aliases such as waifu.exe
        // before reading the original filename's .source record. Recheck on hits.
        if real
            .parent()?
            .file_name()?
            .eq_ignore_ascii_case(".mise-bins")
        {
            let filename = real.file_name()?.to_str()?;
            let record = real.with_file_name(format!(".{filename}.source"));
            let value = fs::read_to_string(record).ok()?;
            let relative = Path::new(value.trim_end());
            if !relative
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
                || !relative.file_name()?.eq_ignore_ascii_case(filename)
            {
                return None;
            }
            let source = self.version.join(relative);
            if !source.is_file() || !source.canonicalize().ok()?.starts_with(&install) {
                return None;
            }
            return Some(source);
        }
        Some(self.entry.clone())
    }
}

fn cached(state: &Inputs, root: &Path, name: &str) -> Option<Selection> {
    let meta = fs::symlink_metadata(&state.cache).ok()?;
    if !meta.is_file()
        || meta.len() > 131072
        || meta.modified().ok()?.elapsed().ok()? > Duration::from_secs(86400)
    {
        return None;
    }
    let data = fs::read_to_string(&state.cache).ok()?;
    let (digest, path) = data.split_once('\n')?;
    let selected = Selection::new(root, name, path.into())?;
    (digest == selected.digest(state)?).then_some(selected)
}

fn save(state: &Inputs, selected: &Selection) -> std::io::Result<()> {
    // Each process writes a private file, then publishes one complete record.
    let digest = selected
        .digest(state)
        .ok_or_else(|| std::io::Error::other("installation unavailable"))?;
    let dir = state.cache.parent().unwrap();
    fs::create_dir_all(dir)?;
    let temp = state
        .cache
        .with_extension(format!("{}.tmp", std::process::id()));
    let mut f = fs::File::create_new(&temp)?;
    let result = write!(f, "{}\n{}", digest, selected.entry.display());
    drop(f);
    if let Err(e) = result.and_then(|_| fs::rename(&temp, &state.cache)) {
        let _ = fs::remove_file(temp);
        return Err(e);
    }
    Ok(())
}

fn lookup(mise: &Path, root: &Path, name: &str) -> Option<Selection> {
    // No filters on the resolver: preserve aliases, project trust, environment
    // overrides, locks and the exact behavior of the installed mise release.
    let output = Command::new(mise)
        .args(["which", name])
        .env("MISE_SHIM_LOOKUP", "1")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    // An unrelated unavailable tool (e.g. a Unix-only dependency) must not
    // prevent caching. Preserve its diagnostic on the miss. For trust notices,
    // prompts, errors or unexpected output, defer to the full dispatcher.
    let stderr = std::str::from_utf8(&output.stderr).ok()?;
    if !stderr
        .lines()
        .all(|line| line.starts_with("mise WARN  No versions found for "))
    {
        return None;
    }
    if !stderr.is_empty() {
        eprint!("{stderr}");
    }
    let value = std::str::from_utf8(&output.stdout)
        .ok()?
        .trim_end_matches(['\r', '\n']);
    Selection::new(root, name, value.into())
}

fn child_path(bin: &Path) -> Option<OsString> {
    let dir = bin.parent()?;
    let inherited = env::var_os("PATH")?;
    if env::split_paths(&inherited).next().as_deref() == Some(dir) {
        return Some(inherited);
    }
    // Keep quoting and empty entries on the caller's PATH exactly as received.
    let mut value = env::join_paths([dir]).ok()?;
    value.push(if cfg!(windows) { ";" } else { ":" });
    value.push(inherited);
    Some(value)
}

pub(crate) fn resolve(name: &str) -> Option<Command> {
    let name = name.to_ascii_lowercase();
    let extra = env::var("MISE_SHIM_EXCLUDE").unwrap_or_default();
    if name.starts_with('-') || excluded(&name, &extra) {
        debug("excluded", Path::new(&name));
        return None;
    }
    #[cfg(windows)]
    if crate::windows_process::has_inherited_node_ipc() {
        return None;
    }
    if env::var_os("MISE_SHIM_FAST").is_some_and(|v| v != "1")
        || [
            "__MISE_TASK_TOOL_ARGS",
            "__MISE_ACTIVE_WRAPPERS",
            "__MISE_SHIM_PATH",
            "MISE_SHIM_LOOKUP",
        ]
        .iter()
        .any(|key| env::var_os(key).is_some())
    {
        return None;
    }

    let mise = mise_binary()?;
    let root = inputs::installs()?;
    let Some(state) = inputs::snapshot(&name, &mise, &root).filter(|s| s.supports(&name)) else {
        debug("delegate to mise", Path::new(&name));
        return None;
    };
    let (selected, event) = if let Some(selected) = cached(&state, &root, &name) {
        (selected, "hit")
    } else {
        debug("miss", Path::new(&name));
        let selected = lookup(&mise, &root, &name)?;
        // Do not publish a lookup raced by a project config or install change.
        let after = inputs::snapshot(&name, &mise, &root)?;
        if state.digest != after.digest || state.cache != after.cache {
            return None;
        }
        // Retain script and excluded-provider selections too. Subsequent
        // dispatch goes straight to mise without repeating the extra lookup.
        if save(&state, &selected).is_err() {
            debug("cache write failed", &state.cache);
        }
        (selected, "resolved")
    };
    let Some(bin) = selected.executable(&state, &extra) else {
        debug("delegate to mise", &selected.entry);
        return None;
    };
    debug(event, &bin);
    let mut command = Command::new(&bin);
    command.env("PATH", child_path(&bin)?);
    Some(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn new_tools_are_fast_by_default_and_exclusions_are_exact() {
        for cmd in ["unknown", "nodetool", "mycustom", "rg", "node", "clang++"] {
            assert!(!excluded(cmd, ""));
        }
        for cmd in ["PYTHON", "rustc", "npm", "java", "mise"] {
            assert!(excluded(cmd, ""));
        }
        assert!(excluded("tool", "alpha, Tool.EXE ; beta"));
        assert!(!excluded("tool2", "tool"));
    }

    #[test]
    fn different_package_name_and_cache_validation() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        let dir = root.join("custom-provider/1/bin");
        let bin = dir.join("xyz.exe");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&bin, "tool").unwrap();
        let mut state = Inputs::for_test(root.join("key.txt"));
        let selected = Selection::new(root, "xyz", bin.clone()).unwrap();
        save(&state, &selected).unwrap();
        let hit = cached(&state, root, "xyz").unwrap();
        assert_eq!(hit.executable(&state, ""), Some(bin.clone()));
        assert!(hit.executable(&state, "CUSTOM-provider").is_none());
        assert!(cached(&state, root, "other").is_none());
        state.digest = "second".into();
        assert!(cached(&state, root, "xyz").is_none());
        save(&state, &selected).unwrap();
        assert!(cached(&state, root, "xyz").is_some());
        fs::write(&bin, "replacement tool").unwrap();
        assert!(cached(&state, root, "xyz").is_none());
        fs::remove_file(bin).unwrap();
        assert!(cached(&state, root, "xyz").is_none());
        fs::write(&state.cache, "incomplete").unwrap();
        assert!(cached(&state, root, "xyz").is_none());
    }

    #[test]
    fn scripts_and_runtime_packages_use_standard_dispatch() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        for name in [
            "pkg/latest/tool.cmd",
            "pkg/latest/tool.ps1",
            "pkg/latest/tool",
            "java/21/bin/tool.exe",
        ] {
            let bin = root.join(name);
            fs::create_dir_all(bin.parent().unwrap()).unwrap();
            fs::write(&bin, "").unwrap();
            let selected = Selection::new(root, "tool", bin).unwrap();
            assert!(selected.executable(&Inputs::default(), "").is_none());
        }
    }

    #[test]
    fn reject_other_names_shim_dirs_and_traversal() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        for name in [
            "abc/1/.shims/tool.exe",
            ".shims/1/tool.exe",
            "abc/1/other.exe",
            "abc/tool.exe",
        ] {
            let bin = root.join(name);
            fs::create_dir_all(bin.parent().unwrap()).unwrap();
            fs::write(&bin, "").unwrap();
            assert!(Selection::new(root, "tool", bin).is_none());
        }
        assert!(Selection::new(root, "tool", root.join("abc/../abc/tool.exe")).is_none());
        assert!(
            Selection::new(&root.join("abc"), "tool", root.join(".shims/1/tool.exe")).is_none()
        );
    }

    #[test]
    fn filtered_bin_uses_verified_original_on_every_hit() {
        let temp = tempdir().unwrap();
        let version = temp.path().join("package/latest");
        let bin = version.join(".mise-bins/tool.exe");
        let source = version.join("bin/tool.exe");
        let record = bin.with_file_name(".tool.exe.source");
        for file in [&bin, &source] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }
        let selected = Selection::new(temp.path(), "tool", bin).unwrap();
        let state = Inputs::default();
        assert!(selected.executable(&state, "").is_none());
        fs::write(&record, "bin/tool.exe\n").unwrap();
        assert_eq!(selected.executable(&state, ""), Some(source));
        for unsafe_path in [
            "../latest/bin/tool.exe",
            "bin/wrong.exe",
            "missing/tool.exe",
        ] {
            fs::write(&record, unsafe_path).unwrap();
            assert!(selected.executable(&state, "").is_none());
        }
    }
}
