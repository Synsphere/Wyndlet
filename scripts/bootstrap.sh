#!/usr/bin/env bash
# Sourced by run.sh. No system changes until functions are called.
wyndlet_fail() { printf 'Wyndlet: %s\n' "$*" >&2; return 1; }

wyndlet_root_command() {
    if (( EUID == 0 )); then "$@"
    elif command -v sudo >/dev/null; then sudo -- "$@"
    else wyndlet_fail 'Missing system prerequisites; install them with your administrator or use sudo.'
    fi
}

wyndlet_system_ready() {
    command -v cc >/dev/null && command -v c++ >/dev/null && command -v make >/dev/null &&
        command -v pkg-config >/dev/null && command -v curl >/dev/null && command -v sha256sum >/dev/null &&
        pkg-config --exists alsa libudev x11 xi xkbcommon xkbcommon-x11 wayland-client
}

wyndlet_install_system() {
    if wyndlet_system_ready; then return; fi
    if [[ ${WYNDLET_NO_BOOTSTRAP:-0} == 1 ]]; then wyndlet_fail 'System prerequisites missing and bootstrap is disabled.'; return 1; fi
    printf '%s\n' 'Installing missing native development prerequisites (your package manager may request elevation)...' >&2
    # Let the distro package manager skip already-installed dependencies. Do
    # not rewrite sources, upgrade the distribution or modify GPU drivers.
    if command -v apt-get >/dev/null; then
        wyndlet_root_command apt-get update || return
        wyndlet_root_command apt-get install -y --no-install-recommends build-essential pkg-config curl ca-certificates libasound2-dev libudev-dev libx11-dev libxi-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan1 mesa-vulkan-drivers || return
    elif command -v dnf >/dev/null; then
        wyndlet_root_command dnf install -y gcc gcc-c++ make pkgconf-pkg-config curl ca-certificates alsa-lib-devel systemd-devel libX11-devel libXi-devel libxkbcommon-devel libxkbcommon-x11-devel wayland-devel vulkan-loader mesa-vulkan-drivers || return
    elif command -v pacman >/dev/null; then
        # Never use pacman -Sy alone (partial-upgrade risk).
        wyndlet_root_command pacman -S --needed --noconfirm base-devel pkgconf curl ca-certificates alsa-lib systemd-libs libx11 libxi libxkbcommon libxkbcommon-x11 wayland vulkan-icd-loader vulkan-swrast || return
    elif command -v zypper >/dev/null; then
        wyndlet_root_command zypper --non-interactive install gcc gcc-c++ make pkg-config curl ca-certificates alsa-devel libudev-devel libX11-devel libXi-devel libxkbcommon-devel 'pkgconfig(xkbcommon-x11)' wayland-devel libvulkan1 || return
    else
        wyndlet_fail 'Unsupported package manager. Install a C/C++ toolchain, make, curl, CA certificates, pkg-config, ALSA/libudev/X11/Xi/xkbcommon/xkbcommon-x11/Wayland development libraries and a working graphics driver.'; return 1
    fi
    wyndlet_system_ready || wyndlet_fail 'System dependencies still incomplete after package installation.'
}

wyndlet_host() {
    [[ $(uname -s) == Linux ]] || { wyndlet_fail 'This launcher supports Linux; use Run-Wyndlet.cmd on Windows.'; return 1; }
    # Current desktop target is glibc. Alpine/musl and cross-builds require
    # separate qualification rather than a silently incompatible GNU install.
    getconf GNU_LIBC_VERSION >/dev/null 2>&1 || { wyndlet_fail 'This bootstrap requires a glibc Linux host.'; return 1; }
    case "$(uname -m)" in
        x86_64) printf '%s\n' x86_64-unknown-linux-gnu ;;
        aarch64|arm64) printf '%s\n' aarch64-unknown-linux-gnu ;;
        *) wyndlet_fail 'Unsupported Linux CPU architecture; use x86-64 or ARM64.' ;;
    esac
}

wyndlet_add_cargo_path() {
    local bin="${CARGO_HOME:-$HOME/.cargo}/bin"
    case ":$PATH:" in *":$bin:"*) ;; *) export PATH="$bin:$PATH" ;; esac
}

wyndlet_install_rustup() (
    # Unique scratch and an EXIT trap inside this subshell only.
    local host="$1" scratch url digest
    scratch=$(mktemp -d "${TMPDIR:-/tmp}/wyndlet-bootstrap.XXXXXXXX") || exit 1
    trap 'rm -rf -- "$scratch"' EXIT
    url="https://static.rust-lang.org/rustup/dist/$host/rustup-init"
    printf '%s\n' 'Installing Rustup from the official Rust distribution service (current user only)...' >&2
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --tlsv1.2 -o "$scratch/rustup-init" "$url" || exit 1
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --tlsv1.2 -o "$scratch/rustup-init.sha256" "$url.sha256" || exit 1
    read -r digest _ < "$scratch/rustup-init.sha256" || [[ -n ${digest:-} ]] || exit 1
    [[ $digest =~ ^[a-fA-F0-9]{64}$ ]] || { wyndlet_fail 'Invalid Rustup checksum.'; exit 1; }
    printf '%s  %s\n' "$digest" "$scratch/rustup-init" | sha256sum --check --status || { wyndlet_fail 'Rustup installer checksum mismatch.'; exit 1; }
    chmod 700 "$scratch/rustup-init" || exit 1
    "$scratch/rustup-init" -y --default-host "$host" --default-toolchain none --profile minimal
)

wyndlet_bootstrap() {
    local root="$1" host pin installed components
    host=$(wyndlet_host) || return
    pin=$(sed -nE 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"([0-9]+\.[0-9]+\.[0-9]+)"[[:space:]]*$/\1/p' "$root/rust-toolchain.toml")
    [[ $pin =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { wyndlet_fail 'Expected exact Rust toolchain pin.'; return 1; }
    WYNDLET_TOOLCHAIN="$pin-$host"
    wyndlet_install_system || return
    wyndlet_add_cargo_path
    if ! command -v rustup >/dev/null; then
        [[ ${WYNDLET_NO_BOOTSTRAP:-0} != 1 ]] || { wyndlet_fail 'Rustup not found and bootstrap is disabled.'; return 1; }
        wyndlet_install_rustup "$host" || return
        wyndlet_add_cargo_path
        hash -r
    fi
    command -v rustup >/dev/null || { wyndlet_fail 'Rustup not found after installation.'; return 1; }
    WYNDLET_RUSTUP=$(command -v rustup)
    installed=$("$WYNDLET_RUSTUP" toolchain list) || return
    components=''
    if awk -v pin="$WYNDLET_TOOLCHAIN" '$1 == pin { found=1 } END {exit !found}' <<< "$installed"; then
        components=$("$WYNDLET_RUSTUP" component list --toolchain "$WYNDLET_TOOLCHAIN" --installed) || return
    fi
    if ! grep -qE '^rustfmt(-|$)' <<< "$components" || ! grep -qE '^clippy(-|$)' <<< "$components"; then
        [[ ${WYNDLET_NO_BOOTSTRAP:-0} != 1 ]] || { wyndlet_fail 'Pinned Rust toolchain or components missing and bootstrap disabled.'; return 1; }
        "$WYNDLET_RUSTUP" toolchain install "$WYNDLET_TOOLCHAIN" --profile minimal --component rustfmt --component clippy --no-self-update || return
    fi
    "$WYNDLET_RUSTUP" run "$WYNDLET_TOOLCHAIN" cargo --version
}
