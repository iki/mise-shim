# mise-shim

A Windows executable launcher for [mise](https://mise.jdx.dev/). Based on
[iki/mise-shim](https://github.com/iki/mise-shim) and the
[upstream v2026.12.21 Windows launcher](https://github.com/jdx/mise/tree/v2026.12.21/crates/mise-shim).
The launcher keeps upstream support for task stubs, Node IPC, console interrupts,
argument quoting and recursive shim detection.

## How resolution works

The installed template is a tiny Rust Windows executable. It loads a single
`mise_shim_core.dll` into the same process, using an absolute path embedded at
build time. Windows searches System32 for dependencies. The resolver is shared
by every copy, including generated task launchers. Windows launches use the
same CreateProcessW implementation for direct tools, tasks and mise fallback.
Ordinary children receive only the standard streams. A Node IPC launch keeps
the inherited libuv descriptor table and its original handle numbers.

1. During `mirs`, the .cmd integration runs `mise bin-paths --json` once with
   project discovery stopped at the invocation directory. It records the
   installs root, command names, packages and relative executable layouts in
   `%LOCALAPPDATA%\mise-shim\commands.tsv`. An archive directory containing a
   release number can use a `{version}` placeholder. This inventory contains
   no environment values or per-directory version decisions.
2. On each launch the resolver reads the current config files and environment.
   Missing optional directories eliminate all candidate files beneath them for
   this invocation. Each TOML document is parsed once into a borrowed table.
   The resolver applies it before reading the next file, keeping the winning
   version and discovery settings. It checks system, global and ancestor
   config files, the selected
   `MISE_ENV` profiles, local overrides and `MISE_<TOOL>_VERSION`. It understands
   `.tool-versions` and numeric Node version files when enabled. The installation
   root follows `MISE_INSTALLS_DIR`, `MISE_DATA_DIR` and the Windows data default.
3. It resolves installed versions and prefix or latest junctions on disk.
   A command such as `rg` can come from `ripgrep`. A project can select its own
   package by command name. The resolver validates the executable and follows
   Windows `.mise-bins` source records so the child sees its adjacent DLLs.
   Only the selected executable's directory is prepended to the inherited PATH.

The native path has no per-working-directory cache to prime. The shim never
runs `mise which`. Re-run `mirs` after adding tools or changing a package's
binary layout. Straightforward same-name installs can also resolve without an
inventory entry.

## When mise handles the command

The native path is a subset of mise. It does not evaluate arbitrary templates,
source shell scripts, inject secrets, run updates or install missing versions.
A project TOML must be under a trusted path configured globally or through
`MISE_TRUSTED_CONFIG_PATHS`. Other trust mechanisms are left to mise.
Unsupported or ambiguous resolutions, including lockfiles, custom discovery,
wrappers, relevant environment directives and scripts, delegate directly to
`mise x -- <command>`. Standard dispatch uses mise's own environment and PATH.
For a command that needs the global shell environment source, add an exclusion.

The [default exclusions](src/fast.rs) cover Rustup proxies, Python, Java, Go,
mise and common script commands. Use additional command or package names in the
calling environment. Case, an optional .exe suffix and spaces around separators
are ignored. For example, in CMD the following setting delegates eza and all
commands from worktrunk.

```cmd
set "MISE_SHIM_EXCLUDE=eza,worktrunk"
```

Set `MISE_SHIM_DEBUG=1` for selection diagnostics or `MISE_SHIM_FAST=0` to
force standard dispatch. Clear a variable with `set NAME=`.

## Build and test

Install Rust with the MSVC toolchain and Visual Studio C++ Build Tools including
the Windows SDK. Run these commands from this repository in CMD.

```cmd
vc.cmd cargo test --locked
vc.cmd cargo clippy --locked --all-targets -- -D warnings
build.cmd
```

`build.cmd` needs the absolute destination directory in `BINROOT`. It creates
`mise-shim.exe` and `mise_shim_core.dll` in the repository root. Keep the two
files together when deploying. The DLL must remain at its compiled path.
The final Cargo invocation builds just the `cdylib` so full link-time
optimization can eliminate unused code across crates. The standalone build
and tests still use the `rlib`.
Rebuild when moving BINROOT. For a larger standalone build use
`vc.cmd cargo build --locked --release` without the tiny feature. Leave the
executable uncompressed to preserve its mise markers.

To test the release pair before deploying, use this batch snippet with a
temporary BINROOT. Set `MISE_SHIM_TEST_NODE` to a real Node executable for
the optional fork and IPC test. The commands below use the default Node
install layout under MISE_INSTALLS_DIR.

```cmd
setlocal
set "BINROOT=%CD%"
set "MISE_SHIM_TEST_BINARY=%CD%\mise-shim.exe"
set "MISE_SHIM_TEST_NODE=%MISE_INSTALLS_DIR%\node\latest\node.exe"
call build.cmd && call vc.cmd cargo test --locked -- --include-ignored
endlocal
```

Rebuild for the intended BINROOT before copying the pair elsewhere.

## Install in the .cmd environment

Run `install.cmd` to build both files, copy them into BINROOT and invoke
`mirs --force`. The .cmd helper copies the launcher beside the real `mise.exe`
and refreshes the inventory. `mius` reapplies the custom template after a mise
upgrade. The first replaced template is saved as `mise-shim.exe.original`.
To roll back, move the custom template out of BINROOT and run `mius` to
reinstall the stock release. Keep the shared DLL until all generated copies
using it have been replaced. The old `reshim.bat` is for legacy .cmd shims only.

## License

[MIT](LICENSE.md).
