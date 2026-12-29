//! Native dispatch using the current directory and installed versions.
use crate::inputs;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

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

    fn executable(&self, extra: &str) -> Option<PathBuf> {
        let package = self.provider.file_name()?.to_str()?;
        if excluded(package, extra) || !self.entry.extension()?.eq_ignore_ascii_case("exe") {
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
        // before reading the original filename's .source record. Recheck on every launch.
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

pub(crate) struct Direct {
    pub(crate) bin: PathBuf,
    pub(crate) path: OsString,
}

pub(crate) fn resolve(name: &str) -> Option<Direct> {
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

    let root = inputs::installs()?;
    let Some(entry) = inputs::resolve(&name, &root) else {
        debug("delegate to mise", Path::new(&name));
        return None;
    };
    let selected = Selection::new(&root, &name, entry)?;
    let Some(bin) = selected.executable(&extra) else {
        debug("delegate to mise", &selected.entry);
        return None;
    };
    debug("local", &bin);
    Some(Direct {
        path: child_path(&bin)?,
        bin,
    })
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
    fn provider_exclusion_applies_to_arbitrary_commands() {
        let temp = tempdir().unwrap();
        let entry = temp.path().join("provider/1/bin/arbitrary.exe");
        fs::create_dir_all(entry.parent().unwrap()).unwrap();
        fs::write(&entry, "").unwrap();
        let selection = Selection::new(temp.path(), "arbitrary", entry.clone()).unwrap();
        assert_eq!(selection.executable(""), Some(entry));
        assert!(selection.executable("PROVIDER").is_none());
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
            assert!(selected.executable("").is_none());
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
        assert!(selected.executable("").is_none());
        fs::write(&record, "bin/tool.exe\n").unwrap();
        assert_eq!(selected.executable(""), Some(source));
        for unsafe_path in [
            "../latest/bin/tool.exe",
            "bin/wrong.exe",
            "missing/tool.exe",
        ] {
            fs::write(&record, unsafe_path).unwrap();
            assert!(selected.executable("").is_none());
        }
    }
}
