#!/bin/sh
# Builds the sandbox to be given to others: in release, and without the
# directories of this machine, the user's name among them. rustc writes the
# path of each source file into the binary, for panic messages; those of the
# dependencies and of the standard library are absolute.
#
#   sh scripts/dist.sh          both builds below
#   sh scripts/dist.sh native   target/dist/release/sandbox (.exe on Windows)
#                               and the game's module, sandbox_game.wasm, which
#                               goes beside it
#   sh scripts/dist.sh web      target/dist/web, made by Trunk: the page, the
#                               program and sandbox_game.wasm, which it fetches
#
# It fails if a path is left. The flags are not in the release profile's
# config because they name this machine's directories. Cargo does the same by
# itself from Rust 1.101 on (the `trim-paths` profile option): with a toolchain
# that new, use that and keep only the search.
cd "$(dirname "$0")/.." || exit 1

# rustc and cargo on Windows write `C:\...`, and Git Bash says `/c/...`.
native_path() {
    if command -v cygpath >/dev/null 2>&1; then
        cygpath -w "$1"
    else
        printf '%s\n' "$1"
    fi
}

root=$(native_path "$(pwd)") || exit 1
home=$(native_path "$HOME") || exit 1
cargo_home=$(native_path "${CARGO_HOME:-$HOME/.cargo}") || exit 1
sysroot=$(rustc --print sysroot) || exit 1

# A directory of its own: other flags would make cargo build everything again
# each time a build with them and one without alternate.
CARGO_TARGET_DIR=$(native_path "$(pwd)/target/dist") || exit 1
export CARGO_TARGET_DIR

# The variable separates flags with the byte 0x1f, so a path may have spaces.
# It takes the place of RUSTFLAGS. The new prefixes have no leading slash, or
# Git Bash would turn them into Windows paths.
CARGO_ENCODED_RUSTFLAGS=$(printf '%s\037%s\037%s' \
    "--remap-path-prefix=$root=hive" \
    "--remap-path-prefix=$cargo_home=cargo" \
    "--remap-path-prefix=$sysroot=rust")
export CARGO_ENCODED_RUSTFLAGS

# Fails if a file under $1 names a directory of this machine, with either
# slash.
search() {
    if [ ! -e "$1" ]; then
        echo "error: $1 was not built"
        return 1
    fi
    for path in "$root" "$home" "$cargo_home" "$sysroot"; do
        for form in "$path" "$(printf '%s' "$path" | tr '\\' /)"; do
            # Bytes, not text (LC_ALL), and no -i, with which Git Bash's grep
            # crashes on a backslash. Only an exit code of 1 is "not found".
            LC_ALL=C grep -ralF -e "$form" "$1"
            case $? in
            1) ;;
            0)
                echo "error: the files above name $form"
                return 1
                ;;
            *)
                echo "error: the search of $1 failed"
                return 1
                ;;
            esac
        done
    done
    echo "no path of this machine in $1"
}

native() {
    cargo build --release -p sandbox || return $?
    exe=target/dist/release/sandbox
    [ -f "$exe.exe" ] && exe=$exe.exe
    search "$exe" || return $?
    module
}

# The game as the module the native program loads from beside it (ADR 0035).
module() {
    cargo build --release -p sandbox-game --features module \
        --target wasm32-unknown-unknown || return $?
    wasm=target/dist/release/sandbox_game.wasm
    cp target/dist/wasm32-unknown-unknown/release/sandbox_game.wasm "$wasm" || return $?
    search "$wasm"
}

web() {
    # SANDBOX_DIST: the hook that builds the module (build-module.mjs) fails
    # on any error and writes no build file.
    SANDBOX_DIST=1 trunk -C examples/sandbox build --release \
        --dist "$CARGO_TARGET_DIR/web" || return $?
    search target/dist/web
}

case "${1:-}" in
'') native && web ;;
native) native ;;
web) web ;;
*)
    echo "usage: sh scripts/dist.sh [native | web]" >&2
    exit 2
    ;;
esac
