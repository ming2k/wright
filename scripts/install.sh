#!/bin/sh
# Build and install wright from this source checkout.
#
# Usage: scripts/install.sh [options]
#
# Options:
#   --prefix DIR     Installation prefix (default: /usr, or $PREFIX). This is the
#                    same path the wright package uses, so a source build replaces
#                    the packaged one instead of shadowing it. On a distro with
#                    another package manager, pass --prefix /usr/local.
#   --destdir DIR    Stage files under DIR, for packaging (default: $DESTDIR)
#   --sysconfdir DIR Config directory for --with-config (default: /etc)
#   --with-config    Install wright.toml.example as SYSCONFDIR/wright/wright.toml
#                    unless a config already exists there
#   --no-build       Skip `cargo build`; install the existing release artifacts
#   --uninstall      Remove previously installed files (config is left alone)
#   -h, --help       Show this help
#
# Environment:
#   CARGO, CARGO_TARGET_DIR, CARGO_BUILD_FLAGS (extra flags for cargo build)
#
# Files that need root are installed via sudo or doas when the target is not
# writable by the current user.

set -eu

PREFIX=${PREFIX:-/usr}
DESTDIR=${DESTDIR:-}
SYSCONFDIR=/etc
WITH_CONFIG=0
BUILD=1
UNINSTALL=0
CARGO=${CARGO:-cargo}

usage() {
    sed -n '2,/^$/{s/^# \{0,1\}//;p}' "$0"
}

die() {
    printf 'install.sh: error: %s\n' "$*" >&2
    exit 1
}

info() {
    printf '==> %s\n' "$*"
}

while [ $# -gt 0 ]; do
    case $1 in
        --prefix) [ $# -ge 2 ] || die "--prefix needs a value"; PREFIX=$2; shift ;;
        --prefix=*) PREFIX=${1#*=} ;;
        --destdir) [ $# -ge 2 ] || die "--destdir needs a value"; DESTDIR=$2; shift ;;
        --destdir=*) DESTDIR=${1#*=} ;;
        --sysconfdir) [ $# -ge 2 ] || die "--sysconfdir needs a value"; SYSCONFDIR=$2; shift ;;
        --sysconfdir=*) SYSCONFDIR=${1#*=} ;;
        --with-config) WITH_CONFIG=1 ;;
        --no-build) BUILD=0 ;;
        --uninstall) UNINSTALL=1 ;;
        -h | --help) usage; exit 0 ;;
        *) die "unknown option: $1 (see --help)" ;;
    esac
    shift
done

[ "$(uname -s)" = Linux ] || die "wright only supports Linux"

ROOT=$(cd "$(dirname "$0")/.." && pwd)
[ -f "$ROOT/Cargo.toml" ] && [ -f "$ROOT/src/bin/wright.rs" ] \
    || die "run this script from a wright source checkout"

TARGET_DIR=${CARGO_TARGET_DIR:-$ROOT/target}
case $TARGET_DIR in /*) ;; *) TARGET_DIR=$ROOT/$TARGET_DIR ;; esac

BINDIR=$DESTDIR$PREFIX/bin
MANDIR=$DESTDIR$PREFIX/share/man/man1
BASHDIR=$DESTDIR$PREFIX/share/bash-completion/completions
ZSHDIR=$DESTDIR$PREFIX/share/zsh/site-functions
FISHDIR=$DESTDIR$PREFIX/share/fish/vendor_completions.d
CONFDIR=$DESTDIR$SYSCONFDIR/wright

# Run a command with root privileges only when the destination needs it.
SUDO=
need_root_for() {
    dir=$1
    while [ ! -e "$dir" ]; do dir=$(dirname "$dir"); done
    if [ ! -w "$dir" ] && [ "$(id -u)" -ne 0 ]; then
        if command -v sudo >/dev/null 2>&1; then
            SUDO=sudo
        elif command -v doas >/dev/null 2>&1; then
            SUDO=doas
        else
            die "$dir is not writable and neither sudo nor doas is available"
        fi
    fi
}

for d in "$BINDIR" "$MANDIR" "$BASHDIR" "$ZSHDIR" "$FISHDIR"; do
    need_root_for "$d"
done
[ "$WITH_CONFIG" -eq 1 ] && need_root_for "$CONFDIR"

run() {
    $SUDO "$@"
}

if [ "$UNINSTALL" -eq 1 ]; then
    # Refuse to delete files a wright package owns; that would leave the
    # package database pointing at missing files.
    if [ -z "$DESTDIR" ] && [ -e "$BINDIR/wright" ] && command -v wright >/dev/null 2>&1 \
        && wright info --owner "$BINDIR/wright" >/dev/null 2>&1; then
        die "$BINDIR/wright is owned by a wright package; use 'wright remove wright' instead"
    fi
    info "Removing wright from $DESTDIR$PREFIX"
    run rm -f "$BINDIR/wright" \
        "$BASHDIR/wright" "$ZSHDIR/_wright" "$FISHDIR/wright.fish"
    run find "$MANDIR" -maxdepth 1 -name 'wright*.1' -type f -exec rm -f {} + 2>/dev/null || true
    info "Done. Configuration and state under $SYSCONFDIR/wright and /var/lib/wright were left in place."
    exit 0
fi

if [ "$BUILD" -eq 1 ]; then
    command -v "$CARGO" >/dev/null 2>&1 \
        || die "cargo not found; install a Rust toolchain (MSRV in Cargo.toml) from https://rustup.rs"
    info "Building wright (release)"
    # shellcheck disable=SC2086  # CARGO_BUILD_FLAGS is intentionally word-split
    (cd "$ROOT" && CARGO_TARGET_DIR=$TARGET_DIR "$CARGO" build --release --locked ${CARGO_BUILD_FLAGS:-})
fi

BIN=$TARGET_DIR/release/wright
[ -x "$BIN" ] || die "$BIN not found; build first or drop --no-build"

info "Installing binary to $BINDIR"
run install -Dm755 "$BIN" "$BINDIR/wright"

if ls "$TARGET_DIR"/man/wright*.1 >/dev/null 2>&1; then
    info "Installing man pages to $MANDIR"
    run install -d "$MANDIR"
    # Drop pages for subcommands that no longer exist before copying new ones.
    run find "$MANDIR" -maxdepth 1 -name 'wright*.1' -type f -exec rm -f {} +
    run install -m644 "$TARGET_DIR"/man/wright*.1 "$MANDIR/"
else
    info "No man pages in $TARGET_DIR/man; skipping"
fi

COMP=$TARGET_DIR/completions
if [ -d "$COMP" ]; then
    info "Installing shell completions"
    [ -f "$COMP/wright.bash" ] && run install -Dm644 "$COMP/wright.bash" "$BASHDIR/wright"
    [ -f "$COMP/_wright" ] && run install -Dm644 "$COMP/_wright" "$ZSHDIR/_wright"
    [ -f "$COMP/wright.fish" ] && run install -Dm644 "$COMP/wright.fish" "$FISHDIR/wright.fish"
else
    info "No completions in $COMP; skipping"
fi

if [ "$WITH_CONFIG" -eq 1 ]; then
    if [ -e "$CONFDIR/wright.toml" ]; then
        info "Keeping existing $CONFDIR/wright.toml"
    else
        info "Installing default config to $CONFDIR/wright.toml"
        run install -Dm644 "$ROOT/wright.toml.example" "$CONFDIR/wright.toml"
    fi
fi

info "Installed $("$BIN" --version 2>/dev/null || echo wright)"
if [ -z "$DESTDIR" ]; then
    case ":$PATH:" in
        *":$PREFIX/bin:"*) ;;
        *) info "Note: $PREFIX/bin is not on your PATH" ;;
    esac
fi
