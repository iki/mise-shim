//! Resolve the local subset of mise's config hierarchy, lowest precedence first.
//! No version sorting, network access, templates or shell evaluation. Unknown
//! semantics must reach the normal dispatcher instead of choosing a default.
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use toml::de::{DeTable as Table, DeValue as Value};

pub(crate) fn path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn installs() -> Option<PathBuf> {
    path("MISE_INSTALLS_DIR")
        .or_else(|| {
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
        .filter(|p| p.is_absolute())
}

pub(crate) fn single_part(s: &str) -> bool {
    !s.contains(['/', '\\', ':', '\0'])
        && !s.ends_with(['.', ' '])
        && matches!(Path::new(s).components().next(), Some(Component::Normal(_)))
}

fn read(file: &Path) -> Option<Option<String>> {
    match fs::metadata(file) {
        Ok(meta) if meta.is_file() && meta.len() <= 4 * 1024 * 1024 => {
            let mut text = fs::read_to_string(file).ok()?;
            if text.starts_with('\u{feff}') {
                text.remove(0);
            }
            Some(Some(text))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(None),
        _ => None,
    }
}

fn inside(file: &Path, root: &Path) -> bool {
    if !root.is_absolute() {
        return false;
    }
    let Ok(parent) = root.canonicalize() else {
        return false;
    };
    file.starts_with(parent)
}

// DeTable borrows the input. Check numeric bounds that the former Serde
// conversion checked, even for values outside the selected tool's settings.
fn parse(text: &str) -> Option<Table<'_>> {
    fn valid(value: &Value<'_>) -> bool {
        match value {
            Value::Table(t) => t.values().all(|v| valid(v.get_ref())),
            Value::Array(a) => a.iter().all(|v| valid(v.get_ref())),
            Value::Integer(n) => i64::from_str_radix(n.as_str(), n.radix()).is_ok(),
            Value::Float(n) => n
                .as_str()
                .parse::<f64>()
                .is_ok_and(|f| !f.is_infinite() || n.as_str().contains("inf")),
            _ => true,
        }
    }
    let table = Table::parse(text).ok()?.into_inner();
    table.values().all(|v| valid(v.get_ref())).then_some(table)
}

// Apply each document while its input is alive. Only the winning tool and
// version, trust roots and discovery settings survive to the next layer.
struct Layers<'a> {
    name: &'a str,
    package: &'a str,
    root: &'a Path,
    selected: Option<(&'a str, String)>,
    trusted: Vec<PathBuf>,
    globals: Vec<PathBuf>,
    envs: Vec<String>,
    node_files: bool,
    auto_env: bool,
}

impl<'a> Layers<'a> {
    fn new(name: &'a str, package: &'a str, root: &'a Path) -> Self {
        Self {
            name,
            package,
            root,
            selected: None,
            trusted: Vec::new(),
            globals: Vec::new(),
            envs: Vec::new(),
            node_files: false,
            auto_env: false,
        }
    }

    fn trusted(&self, file: &Path) -> bool {
        self.trusted.iter().any(|root| inside(file, root))
    }

    fn config(&mut self, file: &Path, global: bool) -> Option<()> {
        let Some(text) = read(file)? else {
            return Some(());
        };
        let real = file.canonicalize().ok()?;
        if self.globals.contains(&real) {
            return Some(());
        }
        if !global && !self.trusted(&real) {
            return None;
        }
        let data = parse(&text)?;
        if global {
            self.globals.push(real)
        }
        if let Some(settings) = data.get("settings").and_then(|v| v.get_ref().as_table()) {
            for key in [
                "disable_tools",
                "enable_tools",
                "lockfile",
                "locked",
                "frozen",
                "paranoid",
                "ignored_config_paths",
                "project_tools_only",
                "idiomatic_version_file_disable_tools",
                "idiomatic_version_file_disable_files",
                "override_config_filenames",
            ] {
                if settings.contains_key(key) {
                    return None;
                }
            }
            if global && let Some(paths) = settings.get("trusted_config_paths") {
                for p in paths.get_ref().as_array()? {
                    self.trusted.push(PathBuf::from(p.get_ref().as_str()?));
                }
            }
            if let Some(tools) = settings.get("idiomatic_version_file_enable_tools") {
                self.node_files |= tools
                    .get_ref()
                    .as_array()?
                    .iter()
                    .any(|v| v.get_ref().as_str() == Some("node"));
            }
            if let Some(auto) = settings.get("auto_env") {
                self.auto_env = auto.get_ref().as_bool()?;
            }
        }
        self.apply(&data, global)
    }

    fn versions(&mut self, file: &Path, global: bool) -> Option<()> {
        let Some(text) = read(file)? else {
            return Some(());
        };
        if !global && !self.trusted(&file.canonicalize().ok()?) {
            return None;
        }
        let mut by_package = None;
        let mut by_name = None;
        for line in text.lines() {
            let mut fields = line.split('#').next()?.split_whitespace();
            let Some(key) = fields.next() else { continue };
            if !matches_tool(key, self.name) && !matches_tool(key, self.package) {
                continue;
            }
            let version = fields.collect::<Vec<_>>().join(" ");
            if !plain_version(&version) {
                return None;
            }
            if key == self.name {
                by_name = Some((self.name, version));
            } else if key == self.package {
                by_package = Some((self.package, version));
            }
        }
        if let Some(selected) = by_name.or(by_package) {
            self.selected = Some(selected);
        }
        Some(())
    }

    fn dir(&mut self, dir: &Path, global: bool) -> Option<()> {
        if !dir.is_absolute() {
            return None;
        }
        if !dir.try_exists().ok()? {
            return Some(());
        }
        if dir.join(".miserc.toml").try_exists().ok()? {
            return None;
        }
        let mut stems = Vec::new();
        if global {
            if dir.join("conf.d").try_exists().ok()? {
                return None;
            }
            stems.extend(["config", "mise"]);
        } else {
            // A missing optional directory rules out all of its config,
            // profile and lock files. Probe again on each invocation. Keep
            // the same stem order within every suffix and delegate on errors.
            if dir.join(".config").try_exists().ok()? {
                if config_dir(&dir.join(".config/mise"))? {
                    stems.extend([".config/mise/config", ".config/mise/mise"]);
                }
                stems.push(".config/mise");
            }
            if config_dir(&dir.join(".mise"))? {
                stems.push(".mise/config");
            }
            if config_dir(&dir.join("mise"))? {
                stems.push("mise/config");
            }
            stems.extend(["mise", ".mise"]);
            // Idiomatic files have lower precedence than .tool-versions and TOML.
            if self.node_files {
                for name in [".nvmrc", ".node-version"] {
                    if let Some(text) = read(&dir.join(name))? {
                        let version = text.trim().trim_start_matches('v');
                        if !version.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
                            return None;
                        }
                        if self.name == "node" || self.package == "node" {
                            self.selected = Some(("node", version.to_owned()));
                        }
                    }
                }
            }
            self.versions(&dir.join(".tool-versions"), false)?;
        }
        let mut suffixes = vec![String::new()];
        suffixes.extend(self.envs.iter().map(|s| format!(".{s}")));
        suffixes.push(".local".into());
        suffixes.extend(self.envs.iter().map(|s| format!(".{s}.local")));
        for suffix in suffixes {
            for stem in &stems {
                let base = format!("{stem}{suffix}");
                if dir.join(format!("{base}.lock")).try_exists().ok()? {
                    return None;
                }
                self.config(&dir.join(format!("{base}.toml")), global)?;
            }
        }
        Some(())
    }

    fn load(cwd: &Path, name: &'a str, package: &'a str, root: &'a Path) -> Option<Self> {
        for key in [
            "MISE_NO_CONFIG",
            "MISE_OVERRIDE_CONFIG_FILENAMES",
            "MISE_OVERRIDE_TOOL_VERSIONS_FILENAMES",
            "MISE_DEFAULT_CONFIG_FILENAME",
            "MISE_DEFAULT_TOOL_VERSIONS_FILENAME",
            "MISE_ENV_FILE",
            "MISE_CONFIG_ROOT",
            "MISE_FROZEN",
            "MISE_PARANOID",
            "MISE_IGNORED_CONFIG_PATHS",
            "MISE_ENABLE_TOOLS",
            "MISE_DISABLE_TOOLS",
            "MISE_LOCKED",
            "MISE_PROJECT_TOOLS_ONLY",
            "MISE_TOOL_VERSION",
            "MISE_SAFE",
            "MISE_GLOBAL_CONFIG_ROOT",
            "MISE_EXPERIMENTAL_CONFIG_FILENAMES",
            "MISE_IDIOMATIC_VERSION_FILE_DISABLE_FILES",
            "MISE_IDIOMATIC_VERSION_FILE_DISABLE_TOOLS",
        ] {
            if env::var_os(key).is_some() {
                return None;
            }
        }
        let home = path("USERPROFILE").or_else(|| path("HOME"))?;
        let config = path("MISE_CONFIG_DIR").unwrap_or_else(|| {
            path("XDG_CONFIG_HOME")
                .unwrap_or_else(|| home.join(".config"))
                .join("mise")
        });
        let system = path("MISE_SYSTEM_CONFIG_DIR")
            .or_else(|| path("MISE_SYSTEM_DIR"))
            .unwrap_or_else(|| cwd.ancestors().last().unwrap_or(cwd).join("etc/mise"));
        let mut layers = Self::new(name, package, root);
        if let Some(trust) = env::var_os("MISE_TRUSTED_CONFIG_PATHS") {
            layers.trusted.extend(env::split_paths(&trust));
        }
        let profile = env::var("MISE_ENV")
            .or_else(|_| env::var("MISE_PROFILE"))
            .or_else(|_| env::var("MISE_ENVIRONMENT"))
            .unwrap_or_default();
        for name in profile.split(',').filter(|v| !v.is_empty()) {
            if !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            {
                return None;
            }
            layers.envs.push(name.into());
        }
        if let Some(file) = path("MISE_SYSTEM_CONFIG_FILE") {
            if !file.is_absolute() || file.with_extension("lock").try_exists().ok()? {
                return None;
            }
            layers.config(&file, true)?;
        } else {
            layers.dir(&system, true)?
        }
        let custom = path("MISE_GLOBAL_CONFIG_FILE").or_else(|| path("MISE_CONFIG_FILE"));
        if let Some(file) = &custom {
            if !file.is_absolute() || file.with_extension("lock").try_exists().ok()? {
                return None;
            }
            layers.config(file, true)?;
        } else {
            if !matches!(env::var("MISE_USE_TOML").as_deref(), Ok("1" | "true")) {
                layers.versions(&home.join(".tool-versions"), true)?;
            }
            layers.dir(&config, true)?;
        }
        if let Ok(tools) = env::var("MISE_IDIOMATIC_VERSION_FILE_ENABLE_TOOLS") {
            layers.node_files = tools.split(',').any(|name| name == "node");
        }
        let ceilings = env::split_paths(&env::var_os("MISE_CEILING_PATHS").unwrap_or_default())
            .collect::<Vec<_>>();
        let dirs = cwd
            .ancestors()
            .take_while(|d| !ceilings.iter().any(|c| c == d))
            .collect::<Vec<_>>();
        for dir in dirs.into_iter().rev() {
            layers.dir(dir, false)?
        }
        if custom.is_none() {
            layers.config(&config.join("config.override.toml"), true)?;
            for e in layers.envs.clone() {
                layers.config(&config.join(format!("config.{e}.override.toml")), true)?;
            }
        }
        // Platform layers depend on the mise release, .miserc and settings.
        if layers.auto_env || env::var_os("MISE_AUTO_ENV").is_some() {
            return None;
        }
        Some(layers)
    }

    fn apply(&mut self, table: &Table<'_>, global: bool) -> Option<()> {
        if !simple_config(table, self.name, global)
            || (self.name != self.package && !simple_config(table, self.package, global))
        {
            return None;
        }
        let Some(tools) = table.get("tools").and_then(|v| v.get_ref().as_table()) else {
            return Some(());
        };
        for key in [self.package, self.name] {
            let Some(spec) = tools.get(key) else { continue };
            let spec = spec.get_ref();
            if let Some(os) = spec.get("os")
                && !os
                    .get_ref()
                    .as_array()?
                    .iter()
                    .any(|s| s.get_ref().as_str() == Some("windows"))
            {
                return None;
            }
            if let Some(alias) = table.get("tool_alias").and_then(|t| t.get_ref().get(key)) {
                let text = read(&self.root.join(key).join(".mise.backend.toml"))??;
                let meta = parse(&text)?;
                if !alias
                    .get_ref()
                    .as_str()?
                    .eq_ignore_ascii_case(meta.get("full")?.get_ref().as_str()?)
                {
                    return None;
                }
            }
            if let Some(opts) = spec.as_table() {
                for opt in [
                    "path",
                    "exec",
                    "env",
                    "virtualenv",
                    "prefix",
                    "install_env",
                    "source",
                ] {
                    if opts.contains_key(opt) {
                        return None;
                    }
                }
                if !global
                    && ["bin", "filter_bins", "platforms", "rename_exe"]
                        .iter()
                        .any(|k| opts.contains_key(*k))
                {
                    return None;
                }
            }
            self.selected = Some((key, tool_version(spec)?.to_owned()));
        }
        Some(())
    }

    fn selection(self) -> Option<(String, String)> {
        let Self {
            name,
            package,
            root,
            selected,
            ..
        } = self;
        let mut provider = selected.as_ref().map(|(key, _)| *key).unwrap_or(package);
        let mut version = selected.map(|(_, v)| v);
        for key in [package, name] {
            let var = format!(
                "MISE_{}_VERSION",
                key.to_ascii_uppercase().replace('-', "_")
            );
            if let Ok(value) = env::var(var) {
                if key != package && !root.join(key).is_dir() {
                    return None;
                }
                provider = key;
                version = Some(value);
            }
        }
        if name == "node"
            && let Ok(v) = env::var("MISE_NODEJS_VERSION")
        {
            if env::var_os("MISE_NODE_VERSION").is_some() {
                return None;
            }
            version = Some(v);
        }
        let mut v = version?;
        if v.starts_with('v')
            && v.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
            && !root.join(provider).join(&v).is_dir()
        {
            v.remove(0);
        }
        if !single_part(&v)
            || !v
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-+_".contains(&c))
            || matches!(v.as_str(), "system" | "global" | "none")
            || v.starts_with('.')
        {
            return None;
        }
        Some((provider.to_owned(), v))
    }
}

fn config_dir(dir: &Path) -> Option<bool> {
    let exists = dir.try_exists().ok()?;
    if exists && dir.join("conf.d").try_exists().ok()? {
        return None;
    }
    Some(exists)
}

fn matches_tool(key: &str, tool: &str) -> bool {
    key == tool
        || key
            .strip_suffix(tool)
            .is_some_and(|s| s.ends_with(['/', ':']))
}

fn plain_version(version: &str) -> bool {
    !version.contains("{{") && !version.contains("{%") && !version.contains(':')
}

fn tool_version<'a>(spec: &'a Value<'_>) -> Option<&'a str> {
    spec.as_str()
        .or_else(|| spec.get("version")?.get_ref().as_str())
}

fn simple_config(table: &Table<'_>, tool: &str, global: bool) -> bool {
    let prefix = format!("{}_", tool.to_ascii_uppercase().replace('-', "_"));
    for key in [
        "wrappers",
        "hooks",
        "include",
        "includes",
        "env_file",
        "env_path",
        "env_sets",
        "secrets",
        "alias",
        "plugins_override",
    ] {
        if table.contains_key(key) {
            return false;
        }
    }
    if let Some(env) = table.get("env") {
        let Some(vars) = env.get_ref().as_table() else {
            return false;
        };
        for (key, value) in vars {
            let name = key.get_ref().as_ref();
            let upper = name.to_ascii_uppercase();
            if upper == "PATH"
                || upper.starts_with("MISE_")
                || upper.starts_with(&prefix)
                || name.eq_ignore_ascii_case(tool)
                || (name == "_" && (!global || value.get_ref().get("path").is_some()))
            {
                return false;
            }
        }
    }
    if let Some(tools) = table.get("tools").and_then(|v| v.get_ref().as_table()) {
        for (name, spec) in tools {
            if matches_tool(name.get_ref(), tool) {
                let spec = spec.get_ref();
                if !tool_version(spec).is_some_and(plain_version)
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

// The per-command inventory stores package IDs and *relative* bin templates.
// It is produced during reshim. It never contains an active project version.
fn inventory(name: &str, root: &Path) -> Option<(String, Option<String>)> {
    let file = path("LOCALAPPDATA")?.join("mise-shim/commands.tsv");
    let Some(text) = read(&file)? else {
        return Some((name.into(), None));
    };
    let mut lines = text.lines();
    if !Path::new(lines.next()?).eq(root) {
        return Some((name.into(), None));
    }
    let mut entries = lines.filter_map(|line| {
        let (cmd, tail) = line.split_once('\t')?;
        if !cmd.eq_ignore_ascii_case(name) {
            return None;
        }
        tail.split_once('\t')
    });
    let Some((package, relative)) = entries.next() else {
        return Some((name.into(), None));
    };
    if entries.next().is_some() || !single_part(package) || package.starts_with('.') {
        return None;
    }
    Some((package.into(), Some(relative.into())))
}

fn in_version(dir: &Path, name: &str, template: Option<&str>) -> Option<PathBuf> {
    let exe = format!("{name}.exe");
    let bins = dir.join(".mise-bins");
    if bins.is_dir() {
        let bin = bins.join(&exe);
        return bin.is_file().then_some(bin);
    }
    if let Some(template) = template {
        let resolved = dir.canonicalize().ok()?;
        let relative = template.replace("{version}", resolved.file_name()?.to_str()?);
        let rel = Path::new(&relative);
        if !rel
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
            || !rel.file_name()?.eq_ignore_ascii_case(exe.as_str())
        {
            return None;
        }
        let entry = dir.join(rel);
        if entry.is_file() {
            return Some(entry);
        }
    }
    // Newly installed tools and older versions may have a simpler layout.
    let mut paths = [dir.join(&exe), dir.join("bin").join(&exe)]
        .into_iter()
        .filter(|p| p.is_file());
    let first = paths.next()?;
    paths.next().is_none().then_some(first)
}

pub(crate) fn resolve(name: &str, root: &Path) -> Option<PathBuf> {
    if !single_part(name) {
        return None;
    }
    let (package, template) = inventory(name, root)?;
    let layers = Layers::load(&env::current_dir().ok()?, name, &package, root)?;
    let (provider, version) = layers.selection()?;
    let dir = root.join(&provider).join(&version);
    let rel = if provider == package {
        template.as_deref()
    } else {
        None
    };
    in_version(&dir, name, rel)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn borrowed_toml_checks_nested_values_and_applies_quoted_keys() {
        let table = parse(
            r#"
            metadata = [0x2a, 0.125, -inf, 2000-01-01, { key = "data" }]
            [tools]
            "ripgrep" = { version = "\u0031.5", os = ["windows"] }
            rg = """2.0"""
        "#,
        )
        .unwrap();
        let mut layers = Layers::new("rg", "ripgrep", Path::new("."));
        layers.apply(&table, false).unwrap();
        assert_eq!(layers.selected, Some(("rg", "2.0".into())));
        for bad in [
            "a = [1, { n = 9223372036854775808 }]",
            "a = [1e9999]",
            "a = 'unterminated",
            "x = 1\nx = 2",
            "tools.rg = '1'\n[tools]\nrg = '2'",
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn newly_created_config_directories_follow_profile_and_lock_order() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let load = || {
            let mut layers = Layers::new("rg", "ripgrep", dir);
            layers.trusted.push(dir.to_owned());
            layers.envs.push("dev".into());
            layers.dir(dir, false)?;
            Some(layers.selected.map(|(_, v)| v))
        };
        assert_eq!(load(), Some(None));
        for (n, file) in [
            ".config/mise/config.toml",
            ".config/mise/mise.toml",
            ".config/mise.toml",
            ".mise/config.toml",
            "mise/config.toml",
            "mise.toml",
            ".mise.toml",
            ".config/mise/config.dev.toml",
            "mise.local.toml",
            ".mise/config.dev.local.toml",
        ]
        .iter()
        .enumerate()
        {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("[tools]\nripgrep = '{n}'\n")).unwrap();
            assert_eq!(load(), Some(Some(n.to_string())), "{file}");
        }
        let lock = dir.join(".config/mise/mise.dev.lock");
        fs::write(&lock, "").unwrap();
        assert_eq!(load(), None);
        fs::remove_file(lock).unwrap();
        fs::create_dir(dir.join(".mise/conf.d")).unwrap();
        assert_eq!(load(), None);
    }

    #[test]
    fn backend_metadata_and_version_file_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut layers = Layers::new("rg", "ripgrep", root);
        let table =
            parse("[tool_alias]\nripgrep='github:owner/repo'\n[tools]\nripgrep='1'").unwrap();
        fs::create_dir(root.join("ripgrep")).unwrap();
        let metadata = root.join("ripgrep/.mise.backend.toml");
        fs::write(&metadata, "full='other'").unwrap();
        assert!(layers.apply(&table, true).is_none());
        fs::write(metadata, "full='github:owner/repo'").unwrap();
        layers.apply(&table, true).unwrap();
        assert_eq!(layers.selected, Some(("ripgrep", "1".into())));
        let file = root.join(".tool-versions");
        fs::write(&file, "rg 2\nripgrep 3\nrg 4 # local\n").unwrap();
        layers.versions(&file, true).unwrap();
        assert_eq!(layers.selected, Some(("rg", "4".into())));
        fs::write(&file, "ripgrep path:../untrusted").unwrap();
        assert!(layers.versions(&file, true).is_none());
    }

    #[test]
    fn refuse_dynamic_or_untrusted() {
        for text in [
            "[wrappers.fd]\ncommand='other'",
            "[tools]\nfd='{{ env.TAG }}'",
            "[env]\nFD_CUSTOM='yes'",
            "[env]\n_.path=['bin']",
            "[tools]\nfd='path:abc'",
        ] {
            assert!(!simple_config(&parse(text).unwrap(), "fd", false));
        }
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("mise.toml"), "[tools]\nfd='1'").unwrap();
        let mut layers = Layers::new("fd", "fd", tmp.path());
        assert!(layers.dir(tmp.path(), false).is_none());
        layers.trusted.push(tmp.path().to_owned());
        assert!(layers.dir(tmp.path(), false).is_some());
        fs::write(tmp.path().join("mise.lock"), "").unwrap();
        assert!(layers.dir(tmp.path(), false).is_none());
    }
    #[test]
    fn prevent_traversal() {
        for s in ["", "..", ".", r"..\bin", "x/y", "C:evil", "foo."] {
            assert!(!single_part(s))
        }
        assert!(single_part("llvmorg-23.1.7"));
    }
    #[test]
    fn archive_version_is_selected_at_launch() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("pkg-1.2.3-win64/example.exe");
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(&bin, "").unwrap();
        let parent = temp.path().join("1.2.3");
        fs::create_dir_all(parent.join("pkg-1.2.3-win64")).unwrap();
        let target = parent.join("pkg-1.2.3-win64/example.exe");
        fs::copy(&bin, &target).unwrap();
        assert_eq!(
            in_version(&parent, "example", Some("pkg-{version}-win64/example.exe")),
            Some(target)
        );
        assert!(in_version(&parent, "example", Some("../pkg-1.2.3-win64/example.exe")).is_none());
    }
}
