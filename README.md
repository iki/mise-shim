# mise-shim

A Windows executable launcher for [mise](https://mise.jdx.dev/). Based on
[iki/mise-shim](https://github.com/iki/mise-shim) and the
[upstream v2026.12.21 Windows launcher](https://github.com/jdx/mise/tree/v2026.12.21/crates/mise-shim).
The launcher keeps upstream support for task stubs, Node IPC, console interrupts,
argument quoting and recursive shim detection.

## Fast launches

The fast path is on by default for all native tool executables. There is no
command registry to maintain. On a cache miss the launcher asks
`mise which <command>` for the installed file. The result identifies the package
as well as the version, even when the names differ (e.g. `wt` from `worktrunk`).
Each command has its own cache entry. For a Windows `.mise-bins` copy, the
launcher follows its validated `.source` record to find the original executable
and its adjacent DLLs. Only the executable's directory is prepended to the
child's inherited PATH. The parent shell stays unchanged.

### Exclusions

Set `MISE_SHIM_EXCLUDE` in the calling environment to add case-insensitive
command or package names. Commas and semicolons separate entries, and the
`.exe` suffix is optional. Changes apply immediately to cached selections.
For example, the following CMD command delegates `eza` and all commands from
`worktrunk`, including `wt` and `git-wt`.

```cmd
set "MISE_SHIM_EXCLUDE=eza,worktrunk"
```

Clear the extra exclusions with `set MISE_SHIM_EXCLUDE=`. The built-in
[exclusions](src/fast.rs) cover mise, Rust toolchain proxies, Python, Java,
Go and common script commands including npm, npx and gcloud. Ordinary Node
launches are eligible. Inherited Node IPC uses the upstream dispatcher.

Direct launches inherit the caller's environment. They skip reapplying mise's
global environment sources, including secrets, and per-launch updates. Tools
that rely on those features should use the standard dispatcher. Script entry
points, wrappers, dynamic versions, tool-specific environment settings,
unsupported layouts, untrusted or ambiguous lookups and failed validation use the usual `mise x -- <command>` behavior,
including mise's own environment and PATH handling. A script selection inside
the installs directory can be cached to avoid repeated `mise which` lookups.

Each process checks its actual working directory. Cache files under
`%LOCALAPPDATA%\mise-shim\v2` contain a digest and a resolved executable path.
They expire after 24 hours. Keys account for mise environment variables,
including `MISE_INSTALLS_DIR`, `MISE_DATA_DIR`, `MISE_CONFIG_DIR`,
`MISE_GLOBAL_CONFIG_FILE`, `MISE_ENV`, and `MISE_<TOOL>_VERSION`.
Each launch rechecks common global, system and ancestor config and lock files,
`.tool-versions`, common idiomatic files, trust directories and installation
metadata. Cache publication is atomic. Custom discovery rules such as
`.miserc.toml` and `conf.d` defer to mise.

In CMD, `set MISE_SHIM_DEBUG=1` reports cache activity and
`set MISE_SHIM_FAST=0` disables the fast path. Clear either variable with
`set NAME=`. Use `mise which rg` to compare a selection with mise.

## Build and test

Install Rust with the MSVC toolchain and Visual Studio C++ Build Tools including
the Windows SDK. Run these commands from this repository in CMD.

```cmd
vc.cmd cargo test --locked
vc.cmd cargo clippy --locked --all-targets -- -D warnings
build.cmd
```

The build produces `target\release\mise-shim.exe` and `mise-shim.exe` in the
repo root. Leave the executable uncompressed so mise can read its native-shim
marker and compatibility version. Update the version tag in `src/main.rs` only
after checking the launcher contract against a newer mise release.

## Install in the .cmd environment

```cmd
copy /b /y mise-shim.exe "%BINROOT%\mise-shim.exe"
mirs --force
```

With `windows_shim_mode = "exe"`, `mirs` installs the custom template beside
the real `mise.exe` and refreshes the generated copies. `mius` reapplies the
template after self-update. The first replaced template is saved alongside it
as `mise-shim.exe.original`. To return to the stock launcher, move the custom
file out of BINROOT, then run `mius` to reinstall the current release.
The old `reshim.bat` is for legacy .cmd-based shims only.

## License

[MIT](LICENSE.md).
