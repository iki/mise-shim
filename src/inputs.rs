//! Fingerprint resolution inputs, never implement mise's version selection here.
//! A new config below a cached ancestor matters just as much as an edited file.
use sha2::{Digest, Sha256};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub(crate) fn path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn installs() -> Option<PathBuf> {
    path("MISE_INSTALLS_DIR").or_else(|| {
        path("MISE_DATA_DIR")
            .or_else(|| {
                Some(
                    path("XDG_DATA_HOME")
                        .or_else(|| path("LOCALAPPDATA"))?
                        .join("mise"),
                )
            })
            .map(|dir| dir.join("installs"))
    })
}

#[derive(Default)]
struct Fingerprint(Sha256);

impl Fingerprint {
    fn add(&mut self, value: impl AsRef<OsStr>) {
        let bytes = value.as_ref().as_encoded_bytes();
        self.0.update(bytes.len().to_le_bytes());
        self.0.update(bytes);
    }

    fn finish(self) -> String {
        format!("{:x}", self.0.finalize())
    }

    fn stamp(&mut self, file: &Path) -> Option<()> {
        self.add(file);
        if let Some(meta) = metadata(file)? {
            self.add(meta.len().to_string());
            self.add(format!("{:?}", meta.modified().ok()?));
        }
        Some(())
    }
}

fn metadata(file: &Path) -> Option<Option<fs::Metadata>> {
    match fs::metadata(file) {
        Ok(meta) => Some(Some(meta)),
        Err(err) if err.kind() == ErrorKind::NotFound => Some(None),
        _ => None,
    }
}

#[derive(Default)]
pub(crate) struct Inputs {
    pub(crate) cache: PathBuf,
    pub(crate) digest: String,
    configs: Vec<(toml::Table, bool)>,
}

impl Inputs {
    #[cfg(test)]
    pub(crate) fn for_test(cache: PathBuf) -> Self {
        Self {
            cache,
            ..Default::default()
        }
    }

    pub(crate) fn supports(&self, tool: &str) -> bool {
        self.configs
            .iter()
            .all(|(config, global)| simple_config(config, tool, *global))
    }

    // A command need not have the same name as its package. Bind the record
    // to both the exact result from mise and that provider's installation.
    pub(crate) fn selection_digest(&self, provider: &Path, bin: &Path) -> Option<String> {
        let mut hash = Fingerprint::default();
        hash.add(&self.digest);
        hash.add(bin);
        for file in [
            provider,
            &provider.join(".mise.backend.toml"),
            &provider.join("latest"),
            &provider.join("global"),
            bin,
        ] {
            hash.stamp(file)?;
        }
        Some(hash.finish())
    }
}

struct Discovery {
    hash: Fingerprint,
    suffixes: Vec<String>,
    configs: Vec<(toml::Table, bool)>,
    globals: Vec<PathBuf>,
}

impl Discovery {
    fn file(&mut self, file: &Path, config: bool, global: bool) -> Option<()> {
        let Some(meta) = metadata(file)? else {
            return Some(());
        };
        if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
            return None;
        }
        // Follow config symlinks, including a global config linked into a dotfiles repo.
        let real = file.canonicalize().ok()?;
        self.hash.add(file);
        self.hash.add(&real);
        let contents = fs::read(file).ok()?;
        self.hash.0.update(Sha256::digest(&contents));
        if config {
            if global {
                self.globals.push(real.clone());
            }
            let text = std::str::from_utf8(&contents)
                .ok()?
                .trim_start_matches('\u{feff}');
            self.configs
                .push((text.parse().ok()?, global || self.globals.contains(&real)));
        }
        Some(())
    }

    fn family(&mut self, dir: &Path, stem: &str, global: bool) -> Option<()> {
        for i in 0..self.suffixes.len() {
            let name = format!("{stem}{}", self.suffixes[i]);
            self.file(&dir.join(format!("{name}.toml")), true, global)?;
            self.file(&dir.join(format!("{name}.lock")), false, global)?;
        }
        Some(())
    }

    fn config_dir(&mut self, dir: &Path, global: bool) -> Option<()> {
        if metadata(dir)?.is_none() {
            return Some(());
        }
        // Fragment directories and custom discovery rules need the complete resolver.
        if metadata(&dir.join("conf.d"))?.is_some() {
            return None;
        }
        self.family(dir, "config", global)?;
        if global || dir.ends_with(".config/mise") {
            self.family(dir, "mise", global)?;
        }
        Some(())
    }

    fn global(&mut self, file: Option<PathBuf>, dir: &Path) -> Option<()> {
        if let Some(file) = file {
            if !file.is_absolute() {
                return None;
            }
            self.file(&file, true, true)?;
            self.file(&file.with_extension("lock"), false, true)
        } else {
            self.config_dir(dir, true)
        }
    }

    fn project(&mut self, dir: &Path) -> Option<()> {
        if metadata(&dir.join(".miserc.toml"))?.is_some() {
            return None;
        }
        for name in [
            ".tool-versions",
            ".node-version",
            ".nvmrc",
            ".python-version",
            ".ruby-version",
        ] {
            self.file(&dir.join(name), false, false)?;
        }
        for stem in ["mise", ".mise", ".config/mise"] {
            self.family(dir, stem, false)?;
            self.config_dir(&dir.join(stem), false)?;
        }
        Some(())
    }
}

// These native utilities normally use the caller's environment. Keep wrappers,
// path edits, dynamic version expressions and tool-specific env in mise's hands.
fn simple_config(table: &toml::Table, tool: &str, global: bool) -> bool {
    let prefix = format!("{}_", tool.to_ascii_uppercase().replace('-', "_"));
    for key in [
        "wrappers", "hooks", "include", "includes", "env_file", "env_path", "env_sets", "secrets",
    ] {
        if table.contains_key(key) {
            return false;
        }
    }
    if let Some(env) = table.get("env") {
        let Some(vars) = env.as_table() else {
            return false;
        };
        for name in vars.keys() {
            let upper = name.to_ascii_uppercase();
            if upper == "PATH"
                || upper.starts_with("MISE_")
                || upper.starts_with(&prefix)
                || name.eq_ignore_ascii_case(tool)
                || (name == "_" && (!global || vars[name].get("path").is_some()))
            {
                return false;
            }
        }
    }
    if let Some(tools) = table.get("tools").and_then(toml::Value::as_table) {
        for (name, spec) in tools {
            if name == tool
                || name.ends_with(&format!("/{tool}"))
                || name.ends_with(&format!(":{tool}"))
            {
                let Some(version) = spec.as_str().or_else(|| spec.get("version")?.as_str()) else {
                    return false;
                };
                if version.contains("{{")
                    || version.contains("{%")
                    || version.contains(':')
                    || spec.get("env").is_some()
                    || spec.get("exec").is_some()
                {
                    return false;
                }
            }
        }
    }
    true
}

pub(crate) fn snapshot(command: &str, mise: &Path, root: &Path) -> Option<Inputs> {
    let cwd = env::current_dir().ok()?;
    let home = path("USERPROFILE").or_else(|| path("HOME"))?;
    let config = path("MISE_CONFIG_DIR").unwrap_or_else(|| {
        path("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home.join(".config"))
            .join("mise")
    });
    let state = path("MISE_STATE_DIR").unwrap_or_else(|| {
        path("XDG_STATE_HOME")
            .unwrap_or_else(|| home.join(".local/state"))
            .join("mise")
    });
    let system = path("MISE_SYSTEM_CONFIG_DIR")
        .or_else(|| path("MISE_SYSTEM_DIR"))
        .unwrap_or_else(|| cwd.ancestors().last().unwrap_or(&cwd).join("etc/mise"));
    let local = path("LOCALAPPDATA")?;
    if ![&config, &home, &state, &system, &local, root]
        .iter()
        .all(|p| p.is_absolute())
    {
        return None;
    }
    let mut hash = Fingerprint::default();
    hash.add(command);
    for dir in [&cwd, root, &config, &home, &state, &system, mise] {
        hash.add(dir)
    }
    // Hash only, never serialize the environment or config into the cache.
    let mut vars: Vec<_> = env::vars_os()
        .filter_map(|(k, v)| {
            let k = k.to_str()?.to_ascii_uppercase();
            (k.starts_with("MISE_")
                || k.starts_with("ASDF_")
                || k.starts_with("XDG_")
                || matches!(k.as_str(), "HOME" | "PATH" | "PATHEXT" | "CI"))
            .then_some((k, v))
        })
        .collect();
    vars.sort();
    for (name, value) in vars {
        match name.as_str() {
            "MISE_SHIM_DEBUG" | "MISE_SHIM_EXCLUDE" => continue,
            "MISE_NO_CONFIG"
            | "MISE_OVERRIDE_CONFIG_FILENAMES"
            | "MISE_OVERRIDE_TOOL_VERSIONS_FILENAMES"
            | "MISE_DEFAULT_CONFIG_FILENAME"
            | "MISE_DEFAULT_TOOL_VERSIONS_FILENAME"
            | "MISE_ENV_FILE"
            | "MISE_CONFIG_ROOT"
            | "MISE_FROZEN"
            | "MISE_PARANOID"
            | "MISE_SHIM_LOOKUP" => return None,
            _ => {}
        }
        hash.add(name);
        hash.add(value);
    }
    let cache = local
        .join("mise-shim/v2")
        .join(format!("{}.txt", hash.finish()));
    let mut suffixes = vec![String::new(), ".local".into(), ".override".into()];
    let environments = env::var("MISE_ENV")
        .or_else(|_| env::var("MISE_PROFILE"))
        .or_else(|_| env::var("MISE_ENVIRONMENT"))
        .unwrap_or_default();
    for name in ["windows", "windows-x64", "windows-arm64"]
        .into_iter()
        .chain(environments.split(',').filter(|s| !s.is_empty()))
    {
        if !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return None;
        }
        suffixes.extend([
            format!(".{name}"),
            format!(".{name}.local"),
            format!(".{name}.override"),
        ]);
    }
    let mut scan = Discovery {
        hash: Fingerprint::default(),
        configs: Vec::new(),
        suffixes,
        globals: Vec::new(),
    };
    scan.global(
        path("MISE_GLOBAL_CONFIG_FILE").or_else(|| path("MISE_CONFIG_FILE")),
        &config,
    )?;
    scan.global(path("MISE_SYSTEM_CONFIG_FILE"), &system)?;
    scan.file(&home.join(".tool-versions"), false, true)?;
    let ceilings: Vec<_> =
        env::split_paths(&env::var_os("MISE_CEILING_PATHS").unwrap_or_default()).collect();
    for dir in cwd.ancestors() {
        if ceilings.iter().any(|ceiling| ceiling == dir) {
            break;
        }
        scan.project(dir)?;
    }
    for file in [
        mise,
        root,
        &root.join(".mise-installs.toml"),
        &state.join("trusted-configs"),
        &state.join("ignored-configs"),
        &state.join("incomplete-installs"),
    ] {
        scan.hash.stamp(file)?;
    }
    Some(Inputs {
        cache,
        digest: scan.hash.finish(),
        configs: scan.configs,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defer_dynamic_versions_or_custom_environments_to_mise() {
        for text in [
            r#"[tools]
fd = "{{ env.TAG }}""#,
            r#"[wrappers.fd]
command = "other""#,
            r#"[env]
_.path = ["tools"]"#,
            r#"[env]
FD_OPTIONS = "./opts""#,
            "[tools",
            r#"[tools]
fd = "path:../my-fd""#,
        ] {
            assert!(
                !text
                    .parse::<toml::Table>()
                    .is_ok_and(|config| simple_config(&config, "fd", false)),
                "{text}"
            );
        }
        assert!(simple_config(
            &"[tools]\nfd={version='10.5'}".parse().unwrap(),
            "fd",
            false
        ));
    }

    #[test]
    fn detect_new_edited_and_removed_parent_configs_and_locks() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let fingerprint = || {
            let mut scan = Discovery {
                hash: Fingerprint::default(),
                configs: Vec::new(),
                suffixes: vec![String::new(), ".local".into(), ".test".into()],
                globals: Vec::new(),
            };
            scan.project(dir).unwrap();
            scan.hash.finish()
        };
        let empty = fingerprint();
        for path in [
            "mise.toml",
            ".mise.local.toml",
            "mise.test.toml",
            ".config/mise/config.toml",
            ".tool-versions",
            "mise.lock",
            ".nvmrc",
        ] {
            let file = dir.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, "[tools]\nfd='1'").unwrap();
            let first = fingerprint();
            assert_ne!(first, empty, "{path}");
            fs::write(&file, "[tools]\nfd='2'").unwrap();
            assert_ne!(fingerprint(), first, "{path}");
            fs::remove_file(file).unwrap();
            assert_eq!(fingerprint(), empty, "{path}");
        }
    }
}
