#!/bin/sh
# The quality gate of CLAUDE.md as one command. It checks formatting instead
# of applying it, so running it never changes the tree.
#
#   (no argument)  prints everything; stops at the first failing gate.
#   --quiet        for agents, which pay for every line they read: one line
#                  per gate and, for a failing gate, only the lines that name
#                  what failed. The whole output is in target/check/.
#   --wait         waits for a --quiet run that the agent's tool moved to the
#                  background, and prints its summary. It gives up after
#                  170 s, before a tool that moves commands at 180 s would
#                  move it too.
cd "$(dirname "$0")/.." || exit 1
dir=target/check

# ADR 0004, item 9: the simulation builds without a window or a GPU. The
# headless build of `hive` must compile cleanly and pull in neither winit nor
# wgpu (the pattern also catches `wgpu-core` and the like), and its direct
# dependencies are glam, `hive-api`, `hive-jobs`, `hive-module`,
# `hive-persistence`, `hive-physics`, `hive-world` and `hive-worldgen` only.
headless() {
    cargo clippy -p hive --no-default-features --all-targets -- -D warnings || return $?
    tree=$(cargo tree -p hive --no-default-features -e normal) || return $?
    if printf '%s\n' "$tree" | grep -E '(^|[^[:alnum:]_-])(winit|wgpu)([^[:alnum:]_]|$)'; then
        echo "error: the headless build of hive depends on winit or wgpu"
        return 1
    fi
    # Besides glam (ADR 0010), the headless build may use hive-api (ADR 0035),
    # hive-jobs (ADR 0020), hive-module (ADR 0034), hive-persistence (ADR
    # 0030), hive-physics (ADR 0022), hive-world (ADR 0013) and hive-worldgen
    # (ADR 0021), and nothing else. `--depth 1 --prefix none` lists the direct
    # normal dependencies, one name per line after the first, which is `hive`
    # itself.
    direct=$(cargo tree -p hive --no-default-features -e normal --depth 1 --prefix none) || return $?
    extra=$(printf '%s\n' "$direct" | awk 'NR > 1 { print $1 }' | grep -v -x -e glam -e hive-api -e hive-jobs -e hive-module -e hive-persistence -e hive-physics -e hive-world -e hive-worldgen)
    if [ -n "$extra" ]; then
        printf '%s\n' "$extra"
        echo "error: the headless build of hive has normal dependencies besides glam, hive-api, hive-jobs, hive-module, hive-persistence, hive-physics, hive-world and hive-worldgen"
        return 1
    fi
}

# Clippy for the web, the module's side of `hive-api` included (ADR 0033), which
# a game module alone compiles: an example is not among the targets clippy takes
# by default, so the fixture that exports it is named, and so is the feature that
# makes the sandbox's game a module, and the examples that run in Node: the
# meshers from bytes, the cases of `hive-jobs` and of `hive-module`, the engine
# running modules in Web Workers and the engine playing the sandbox's module.
clippy_wasm() {
    cargo clippy --workspace --target wasm32-unknown-unknown -- -D warnings || return $?
    cargo clippy -p hive-api --example module_fixture --target wasm32-unknown-unknown \
        -- -D warnings || return $?
    cargo clippy -p sandbox-game --features module --target wasm32-unknown-unknown \
        -- -D warnings || return $?
    cargo clippy -p hive-mesh --example mesh_cases --target wasm32-unknown-unknown \
        -- -D warnings || return $?
    cargo clippy -p hive-jobs --example job_cases --target wasm32-unknown-unknown \
        -- -D warnings || return $?
    cargo clippy -p hive-module --example wasm_cases --target wasm32-unknown-unknown \
        -- -D warnings || return $?
    cargo clippy -p hive --no-default-features --example worker_cases \
        --target wasm32-unknown-unknown -- -D warnings || return $?
    cargo clippy -p sandbox-game --example play_module --target wasm32-unknown-unknown \
        -- -D warnings
}

# Builds the `cdylib` example $3 of the package $2 for WebAssembly, in release
# as the web build is, and runs the Node script $4 on it, for the gate $1.
wasm_example() {
    if ! command -v node >/dev/null 2>&1; then
        echo "error: the $1 gate needs Node 18 or later on PATH"
        return 1
    fi
    cargo build --release --target wasm32-unknown-unknown -p "$2" \
        --example "$3" || return $?
    # Cargo says where it built: the environment and its config files can both
    # move the target directory, and a guess could check an old module.
    metadata=$(cargo metadata --format-version 1 --no-deps) || return $?
    target=$(printf '%s\n' "$metadata" | node -p \
        'JSON.parse(require("fs").readFileSync(0, "utf8")).target_directory') || return $?
    node "$4" "$target/wasm32-unknown-unknown/release/examples/$3.wasm"
}

# ADR 0019: the same seed gives the same chunks in WebAssembly as on native.
# The cases of `hive-worldgen`'s determinism test, run in Node, whose engine
# (V8) is Chrome's. The module imports nothing. Before them, the values of the
# noise they are made of, which games use too (ADR 0058).
worldgen_wasm() {
    wasm_example worldgen-wasm hive-noise noise_fingerprint scripts/wasm-fingerprint.mjs || return $?
    wasm_example worldgen-wasm hive-worldgen wasm_fingerprint scripts/wasm-fingerprint.mjs
}

# ADR 0043: the meshers run from bytes in Node, in a module whose every import
# throws, and give the meshes they give in place.
mesh_wasm() {
    wasm_example mesh-wasm hive-mesh mesh_cases scripts/wasm-mesh-cases.mjs
}

# The documentation is built while the tests run, but only once they are built:
# both builds take cargo's lock on the target directory. Its output waits in a
# file for the `doc` gate, which comes after.
start_doc() {
    mkdir -p "$dir" || exit 1
    env "RUSTDOCFLAGS=-D warnings" cargo doc --workspace --no-deps >"$dir/doc.out" 2>&1 &
    doc=$!
    # A gate that fails first must not leave cargo running behind it.
    trap wait EXIT
}

finish_doc() {
    wait "$doc"
    code=$?
    cat "$dir/doc.out"
    return "$code"
}

gates() {
    $1 fmt cargo fmt --all --check
    $1 clippy cargo clippy --workspace --all-targets -- -D warnings
    $1 clippy-wasm clippy_wasm
    $1 headless headless
    $1 worldgen-wasm worldgen_wasm
    $1 mesh-wasm mesh_wasm
    $1 test-build node scripts/run-tests.mjs build
    start_doc
    $1 test node scripts/run-tests.mjs run
    $1 doc finish_doc
}

# Until M0 the workspace has no crates, and cargo refuses to run on it.
no_crates() {
    for manifest in crates/*/Cargo.toml examples/*/Cargo.toml; do
        [ -f "$manifest" ] && return 1
    done
    return 0
}

case "${1:-}" in
'')
    if no_crates; then
        echo "no crates yet: nothing to check"
        exit 0
    fi
    loud() {
        name=$1
        shift
        echo "== $name"
        "$@" || exit $?
    }
    gates loud
    echo "all gates passed"
    ;;
--quiet)
    mkdir -p "$dir" || exit 1
    rm -f "$dir/status"
    : >"$dir/summary"
    say() { printf '%s\n' "$*" | tee -a "$dir/summary"; }
    finish() {
        say "GATES EXIT $1"
        echo "$1" >"$dir/status"
        exit "$1"
    }
    if no_crates; then
        say "no crates yet: nothing to check"
        finish 0
    fi
    quiet() {
        name=$1
        shift
        "$@" >"$dir/$name.log" 2>&1
        code=$?
        if [ "$code" -eq 0 ]; then
            say "$name: ok"
            return
        fi
        say "$name: FAILED (the whole output: $dir/$name.log)"
        {
            grep -E '^(error|warning|Diff in|test .* FAILED|---- |thread .* panicked|test result: FAILED)' \
                "$dir/$name.log" | head -n 40
            echo '[last lines]'
            tail -n 25 "$dir/$name.log"
        } | tee -a "$dir/summary"
        finish "$code"
    }
    gates quiet
    say "$(awk '/^test result: ok/ { n += $4 } END { print "tests passed: " n + 0 }' "$dir/test.log")"
    finish 0
    ;;
--wait)
    waited=0
    while [ ! -f "$dir/status" ]; do
        if [ "$waited" -ge 170 ]; then
            echo "still running: run 'sh scripts/check.sh --wait' again."
            echo "If no cargo process is running, the run died: start it again."
            exit 3
        fi
        sleep 5
        waited=$((waited + 5))
    done
    cat "$dir/summary"
    exit "$(cat "$dir/status")"
    ;;
*)
    echo "usage: sh scripts/check.sh [--quiet | --wait]" >&2
    exit 2
    ;;
esac
