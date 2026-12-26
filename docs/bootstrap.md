# Wyndlet fresh-host bootstrap

`Run-Wyndlet.cmd` and `bash scripts/run.sh` are the normal entry points. The source build must work from a clean supported desktop, not rely on an already installed Cargo or a developer shell. This is separate from the strict test/release gates; CI never implicitly provisions development tooling from this launcher.

## Sequence

1. Resolve checkout from script location and require its reviewed Cargo.lock; never generate or update dependencies as a side effect of startup.
2. Select the native supported target and exact version from rust-toolchain.toml. Prefer the existing Rustup proxy, including CARGO_HOME/bin or the default user .cargo/bin; refresh this process's PATH immediately. Preserve an existing global default toolchain.
3. If absent, download the official native Rustup installer and published SHA-256 from the Rust distribution server over HTTPS, compare them, then install under the current account. The sidecar verifies integrity against that HTTPS endpoint, not independent signing or a fixed installer release. Rustup can update the user's PATH in the usual way; it does not require system-wide Rust installation.
4. Install the exact pinned native Rust toolchain and required rustfmt/clippy components if missing. Existing configured toolchains skip install. Build and run through that exact toolchain with --locked.
5. Windows: compile/link a trivial Rust executable in a unique LOCALAPPDATA scratch directory. If it fails, try the Microsoft-signed Visual Studio 2022 Build Tools installer with Desktop C++ workload and recommended SDK components. An existing 2022 Build Tools instance is modified only when missing prerequisites; unrelated IDE editions are not modified by Wyndlet. Use normal UAC approval. Check installer exit code and retry the link probe. Reboot-required statuses stop with explicit instructions. ARM64 requests the ARM64 compiler component too.
6. Linux: before Rust setup, check compiler, make, curl, checksum and pkg-config capabilities for libudev, X11, Xi, xkbcommon, xkbcommon-x11 and Wayland. If missing, request the system package manager to install native prerequisites (apt, dnf, pacman, zypper). Use root or sudo only for system packages. On rolling-release distributions the package index must already be coherent; do not silently perform a distro-wide upgrade. Run the capability probe again. Other package managers may work with manual prerequisites.
7. Launch the standalone desktop. Linux requires DISPLAY or WAYLAND_DISPLAY. Application arguments pass through Cargo's `--` separator. Install errors fail closed. Installer scratch is unique and cleaned on normal exit or handled failure; interrupted OS installers may require their own repair/restart.

No Docker, Potbot service, Xpra backend, model download or driver installation is introduced. Windows and Linux x86-64 are the initial targets; ARM64 has selection logic but has not been qualified. Linux musl and 32-bit targets are not supported by this bootstrap. An appropriate GPU/runtime driver, display session, internet for a fresh build, sufficient disk space and permission to install missing software are necessary; no script can guarantee startup on every OS version or locked-down host.

## Environment options

| Option | Meaning |
| --- | --- |
| `WYNDLET_BOOTSTRAP_ONLY=1` | Prepare/check prerequisites and exit without compiling Wyndlet or opening the GUI. |
| `WYNDLET_NO_BOOTSTRAP=1` | Do not install any missing Rust/system prerequisites; fail with a diagnostic. Cargo's locked dependency download is still permitted if launching. |
| `CARGO_HOME`, `RUSTUP_HOME` | Respect existing Rust installation locations. |

On Windows in a current PowerShell shell, use `$env:WYNDLET_BOOTSTRAP_ONLY='1'; .\scripts\run.ps1` and remove the variable afterwards. The CMD wrapper runs in a child shell, so an already open parent PowerShell window may still have a stale PATH. Open a fresh terminal, or prepend `Join-Path $env:USERPROFILE '.cargo\bin'` (use custom CARGO_HOME if set) to PATH. On Linux the wrapper refreshes its PATH and the standard Rustup installer sets up future shell startup. For manual commands load the usual Rustup environment.

## Validation and limitations

Linux fixture tests exercise path discovery, first installation sequencing, missing-prerequisite refusal, native failure propagation, checksum rejection and scratch cleanup with fake commands; they do not install software. CI also runs real bootstrap-only/no-install prerequisite checks on prepared Windows and Linux hosts. A clean physical Windows install (including UAC and SDK), clean Linux package-manager install, ARM64 and real graphics remain separate acceptance tests. Log OS version, toolchain, package-manager/installer result and actual desktop launch outcome. The no-install checks do not prove first-install execution.

References: [Rustup installation](https://rust-lang.github.io/rustup/installation/other.html) and [Microsoft Visual Studio installer command-line parameters](https://learn.microsoft.com/en-us/visualstudio/install/use-command-line-parameters-to-install-visual-studio).

### X11 runtime dependency recovery

The Ubuntu graphical smoke for [commit 4e1a86b](https://github.com/Synsphere/Wyndlet/actions/runs/51872889796) successfully compiled and built the optimized viewer, but its [startup log artifact](https://github.com/Synsphere/Wyndlet/actions/runs/51872889796/artifacts/17883169129) records a panic loading `libxkbcommon-x11.so.0`. The archive SHA-256 was verified as `6d01f7abb896da01501a33415166287fedccb1bfc575f189ebd944257a630d8d`. The keyboard library is dynamically loaded by winit, so compilation alone and checking only `xkbcommon` do not detect its absence. The launcher now checks the `xkbcommon-x11` pkg-config capability and requests the distro's X11 keyboard development package (which depends on the runtime library). Ubuntu CI explicitly installs `libxkbcommon-x11-dev`. On a minimal Debian/Ubuntu machine this can also be installed with `sudo apt-get install libxkbcommon-x11-dev`. Package resolution is not a substitute for a successful actual GUI launch.

Package references: [Ubuntu Noble](https://packages.ubuntu.com/noble/libxkbcommon-x11-dev), [Fedora](https://packages.fedoraproject.org/pkgs/libxkbcommon/libxkbcommon-x11-devel/), [Arch](https://archlinux.org/packages/extra/x86_64/libxkbcommon-x11/).
