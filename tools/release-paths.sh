# Source from the checkout root. rustc uses the last matching prefix.
# Cargo's encoded flags preserve spaces in checkout and SDK paths.
sdr_release_paths() {
    sep=$(printf '\037')
    flags="${CARGO_ENCODED_RUSTFLAGS:-}"
    if [ -z "$flags" ] && [ -n "${RUSTFLAGS:-}" ]; then
        flags=$(printf '%s' "$RUSTFLAGS" | tr -s ' ' '\037')
    fi
    cargo_home="${CARGO_HOME:-$HOME/.cargo}"
    if [ "${RUNNER_OS:-}" = Windows ]; then
        root=$(cygpath -w "$PWD")
        cargo_home=$(cygpath -w "$cargo_home")
        home_path=$USERPROFILE
    else
        root=$PWD
        home_path=$HOME
    fi
    for pair in "$home_path=." "$root=." "$cargo_home=deps" "${CARGO_TARGET_DIR:-$root/target}=target"; do
        flags="${flags:+$flags$sep}--remap-path-prefix=$pair"
    done
    export CARGO_ENCODED_RUSTFLAGS="$flags"
}
sdr_release_paths
