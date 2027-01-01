#!/bin/sh
# Builds a dist from a clean checkout: `<out-dir>/quantsdig` (release build), `<out-dir>/qrp`
# (the command's old name: a small program that runs `quantsdig` beside it),
# `<out-dir>/BUILD_ID` (the commit sha), `<out-dir>/web/` (the built screen, which the
# Service serves), `<out-dir>/CHANGELOG.md` (the release notes without their PR links, docs/release/README.md)
# and the terms of use and the data-handling document (`<out-dir>/LICENSE` and `<out-dir>/PRIVACY`, from docs/legal/, scripts/legal-docs.mjs)
# and the shipped providers gmo-fx and gmo-coin: `<out-dir>/qrp-provider-gmo-fx` and `<out-dir>/qrp-provider-gmo-coin`
# beside `qrp`, and their declarations `<out-dir>/plugins/gmo-fx/provider.json` and
# `<out-dir>/plugins/gmo-coin/provider.json` (each usable only with the person's own GMO Coin API key; moomoo and
# kabu are never shipped, docs/spec/runtime.md).
# `<out-dir>/provider-kit/` is the kit for writing a provider of one's own (scripts/provider-kit.mjs).
# `<out-dir>/samples/features/` holds the Features of samples/features/ (definitions only), which
# the desktop app saves once at its first start (docs/spec/runtime.md 1.5).
# The paths of the builder's home are not left in the binary.
# Refuses a dirty working tree and an existing out-dir. Needs node and npm.
#
#   scripts/make-dist.sh <out-dir> [--direct-read] [--with-demo] [--handed-out] [--without-connectors | --connectors-dir <dir> [--connector-sources <file>]] [--public-commit <sha>]
#
# --public-commit <sha> (40 hex digits) says that this commit is the one in the public repository: the links of provider-kit/
# that go outside the kit are then the addresses of that commit (scripts/provider-kit.mjs). It must be HEAD (the tree is clean
# already: this stops on a dirty one) or the make stops at the start. Without it the kit names those files by their path in
# the repository, with no address and no commit, and the make never looks at tags. Whether the commit is in the public repository
# is for the release procedure to make sure (docs/release/README.md); nothing is fetched here.
#
# --direct-read builds the command with the older direct moomoo read of an account saved
# before providers (the feature `direct-read`): for one's own machine that has such an account.
# Without it the dist does not carry that read: a dist for other people is made without it.
#
# --handed-out builds the command as the build handed out to other people (the feature `handed-out`):
# it keeps the features of docs/release/shut.json shut (404 FEATURE_SHUT on their API, their providers
# not listed; docs/spec/runtime.md 1.11) unless the home names them in `open-features`. `--with-demo`,
# the dist for other people, implies it; the dist that replaces the running build of one's own machine
# is made without both and shuts nothing.
#
# --with-demo adds `<out-dir>/demo/`, the synthetic data (docs/spec/runtime.md 1.6) that a first
# `install` places under the data root, so that the screens can be tried before any real data is
# fetched. A dist for other people is made with it; one that replaces the running build of one's
# own machine is made without it (it never places the demo over a data root that has data).
#
# --without-connectors makes the dist without the shipped providers (gmo-fx, gmo-coin): no
# program, no declaration of them. It is for a tree that does not hold their sources
# (`examples/provider-gmo-fx`, `examples/provider-gmo-coin`); without the flag such a tree stops here,
# so that a dist for other people never lacks them by accident. Only the flag asks for it (no
# environment variable): it prints the names of the connectors that are not in, at the end, and the dist
# carries the same line in `connectors-not-included.txt`. The dist the installer is made from is not
# made with it (.github/workflows/desktop.yml and installer-check.yml stop on that file).
#
# gmo-fx is two builds (12-28): where its source has the account part (`<source>/account/`, not in the public tree), the dist is
# built with it (`--features account`) and carries `account/provider.json` (it asks for the key); where it has not, the dist
# carries the public part and the tree's `provider.json` (no key). A half of the account part (no mod.rs or no declaration), a
# declaration that does not fit the build (the account part without `params`, the public part with them) stops before any build.
#
# --connectors-dir <dir> builds the shipped providers from the sources in <dir> (it has the layout of examples/:
# `<dir>/provider-gmo-fx/Cargo.toml`, `<dir>/provider-gmo-coin/Cargo.toml`) instead of from this tree: for a tree that holds
# their declarations (`examples/provider-<name>/provider.json`) and not their sources. Only the flag asks for it (no
# environment variable), and it cannot be given with --without-connectors. Before any build it stops unless, for each
# connector, the source is in <dir>, its declaration is byte for byte the one of this tree, the version of its
# Cargo.toml is the declaration's, and <dir> (when it is a git checkout) has no changes. The dist then carries
# `connectors.json` (the version, the hashes and the commit of the sources of each connector, scripts/dist-check.mjs) and the
# make ends with `dist-check check` over it. Without the flag nothing of this runs, and the dist is the one it was.
# A connector that is not in <dir> is built from this tree when the tree has its source (the connectors of the public part), and the
# account part of gmo-fx alone (`<dir>/provider-gmo-fx/account/`, no Cargo.toml) is laid over this tree's gmo-fx in a copy under
# target/; connectors.json says which (`origin: host-tree`, and `overlay`). A <dir> that holds none of them stops, and so does
# an account part that is in the tree and in <dir>.
#
# --connector-sources <file> (only with --connectors-dir) records where the sources come from when they are in more than one
# repository: a ledger (`connector-sources.json`: per connector and part, the repository, the 40-digit commit and the sha256
# of its files; `assembled_in` is the directory they were put together in, whose commit is a record of the place and not of the
# sources). The dist carries it, `connectors.json` records its sha256, and `dist-check check --require-sources` holds the dist
# to it (every connector built from the sources is in it). Without the flag connectors.json is the one it was.
set -eu

usage() {
    echo "usage: scripts/make-dist.sh <out-dir> [--direct-read] [--with-demo] [--handed-out] [--without-connectors | --connectors-dir <dir> [--connector-sources <file>]] [--public-commit <sha>]" >&2
    exit 2
}
[ "$#" -ge 1 ] || usage
out=$1
shift
feature_list=
with_demo=
handed_out=
without_connectors=
connectors_dir=
connector_sources=
public_commit=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --direct-read) feature_list="${feature_list:+$feature_list,}direct-read" ;;
        --with-demo) with_demo=yes; handed_out=yes ;;
        --handed-out) handed_out=yes ;;
        --without-connectors) without_connectors=yes ;;
        --connectors-dir)
            [ "$#" -ge 2 ] && [ -n "$2" ] || usage
            [ -z "$connectors_dir" ] || usage
            connectors_dir=$2
            shift
            ;;
        --public-commit)
            [ "$#" -ge 2 ] && [ -n "$2" ] || usage
            [ -z "$public_commit" ] || usage
            public_commit=$2
            shift
            ;;
        --connector-sources)
            [ "$#" -ge 2 ] && [ -n "$2" ] || usage
            [ -z "$connector_sources" ] || usage
            connector_sources=$2
            shift
            ;;
        *) usage ;;
    esac
    shift
done
if [ -n "$connector_sources" ] && [ -z "$connectors_dir" ]; then
    echo "make-dist: --connector-sources goes with --connectors-dir" >&2
    exit 2
fi
if [ -n "$connector_sources" ] && [ ! -f "$connector_sources" ]; then
    echo "make-dist: --connector-sources $connector_sources is not a file" >&2
    exit 2
fi
if [ -n "$connectors_dir" ] && [ -n "$without_connectors" ]; then
    echo "make-dist: --connectors-dir and --without-connectors cannot be given together" >&2
    exit 2
fi
[ -z "$handed_out" ] || feature_list="${feature_list:+$feature_list,}handed-out"
features=
[ -z "$feature_list" ] || features="--features $feature_list"
root=$(git rev-parse --show-toplevel)
if [ -n "$connectors_dir" ]; then
    if [ ! -d "$connectors_dir" ]; then
        echo "make-dist: --connectors-dir $connectors_dir is not a directory" >&2
        exit 2
    fi
    connectors_dir=$(cd "$connectors_dir" && pwd)
fi

if [ -n "$(git -C "$root" status --porcelain)" ]; then
    echo "make-dist: the working tree is dirty; commit or remove the changes first" >&2
    exit 1
fi
if [ -e "$out" ]; then
    echo "make-dist: $out already exists" >&2
    exit 1
fi
if [ -n "$public_commit" ] && [ "$public_commit" != "$(git -C "$root" rev-parse HEAD)" ]; then
    echo "make-dist: --public-commit $public_commit is not HEAD ($(git -C "$root" rev-parse HEAD)); the kit's links would point at texts that are not these" >&2
    exit 1
fi

# The shipped providers: built from their sources in examples/. A tree without a source stops here
# (before any build) unless the person asked for a dist without them.
gmo="$root/examples/provider-gmo-fx"
gmo_coin="$root/examples/provider-gmo-coin"
# Where the sources are: this tree's examples/ (the declarations are always the tree's). With --connectors-dir, a connector whose
# source (`<dir>/provider-<name>/Cargo.toml`) is in that directory is built from there; one that is not in it is built from this
# tree when the tree has its source (a connector of the public part), and the account part of gmo-fx alone
# (`<dir>/provider-gmo-fx/account/`, no Cargo.toml) is laid over this tree's gmo-fx in a copy under target/.
# A directory that holds none of them stops (it is not the one that was meant), and so does a connector that is in neither.
gmo_src=$gmo
gmo_coin_src=$gmo_coin
gmo_from=tree
coin_from=tree
if [ -n "$connectors_dir" ]; then
    if [ -f "$connectors_dir/provider-gmo-fx/Cargo.toml" ]; then
        gmo_src="$connectors_dir/provider-gmo-fx"
        gmo_from=dir
    elif [ -d "$connectors_dir/provider-gmo-fx/account" ] && [ -f "$root/examples/provider-gmo-fx/Cargo.toml" ]; then
        if [ -e "$root/examples/provider-gmo-fx/account" ]; then
            echo "make-dist: the account part of gmo-fx is in this tree (examples/provider-gmo-fx/account) and in $connectors_dir: it is in one of them" >&2
            exit 1
        fi
        # A half is told by the directory's own path, before anything is copied.
        if [ ! -f "$connectors_dir/provider-gmo-fx/account/mod.rs" ] || [ ! -f "$connectors_dir/provider-gmo-fx/account/provider.json" ]; then
            echo "make-dist: the account part of gmo-fx ($connectors_dir/provider-gmo-fx/account) needs both mod.rs and provider.json" >&2
            exit 1
        fi
        # The copy is rebuilt each time (its target/ stays, so that the build is not made again from nothing).
        overlay="$root/target/make-dist-gmo-fx"
        mkdir -p "$overlay"
        rm -rf "$overlay/src" "$overlay/account"
        cp "$root/examples/provider-gmo-fx/Cargo.toml" "$root/examples/provider-gmo-fx/Cargo.lock" "$overlay/"
        cp -R "$root/examples/provider-gmo-fx/src" "$overlay/src"
        cp -R "$connectors_dir/provider-gmo-fx/account" "$overlay/account"
        gmo_src=$overlay
        gmo_from=overlay
    fi
    if [ -f "$connectors_dir/provider-gmo-coin/Cargo.toml" ]; then
        gmo_coin_src="$connectors_dir/provider-gmo-coin"
        coin_from=dir
    fi
    # A folder of a connector that holds nothing of it is not a connector left to the tree: it stops (it was meant to hold one).
    for name in gmo-fx gmo-coin; do
        if [ -d "$connectors_dir/provider-$name" ] && [ ! -f "$connectors_dir/provider-$name/Cargo.toml" ] \
            && { [ "$name" != gmo-fx ] || [ ! -d "$connectors_dir/provider-gmo-fx/account" ]; }; then
            echo "make-dist: $connectors_dir/provider-$name holds neither its source (Cargo.toml) nor, for gmo-fx, its account part (account/); give it one, or take the folder away to build the connector from this tree." >&2
            exit 1
        fi
    done
    if [ "$gmo_from" = tree ] && [ "$coin_from" = tree ] && [ ! -d "$connectors_dir/provider-gmo-fx" ] && [ ! -d "$connectors_dir/provider-gmo-coin" ]; then
        echo "make-dist: $connectors_dir holds none of the connectors (provider-<name>/Cargo.toml, or provider-gmo-fx/account); a dist of the sources of this tree is made without the flag." >&2
        exit 1
    fi
    [ "$gmo_from" != tree ] || echo "make-dist: gmo-fx: built from this tree (not in $connectors_dir)" >&2
    [ "$gmo_from" != overlay ] || echo "make-dist: gmo-fx: built from this tree with its account part from $connectors_dir" >&2
    [ "$coin_from" != tree ] || echo "make-dist: gmo-coin: built from this tree (not in $connectors_dir)" >&2
fi
absent=
for name in gmo-fx gmo-coin; do
    case "$name" in gmo-fx) src_dir=$gmo_src ;; *) src_dir=$gmo_coin_src ;; esac
    [ -f "$src_dir/Cargo.toml" ] || absent="${absent:+$absent, }$name"
done
if [ -n "$absent" ] && [ -n "$connectors_dir" ]; then
    echo "make-dist: the source of the connector(s) $absent is not in $connectors_dir (provider-<name>/Cargo.toml) nor in this tree." >&2
    exit 1
fi
if [ -n "$absent" ] && [ -z "$without_connectors" ]; then
    echo "make-dist: the source of the connector(s) $absent is not in this tree (examples/provider-<name>/Cargo.toml)." >&2
    echo "make-dist: to make a dist without the connectors on purpose, say so: scripts/make-dist.sh $out --without-connectors" >&2
    exit 1
fi
# The account part of gmo-fx (account/: reads the account, places orders; it is not in the public tree). Where the source
# has it, the dist is built with it (`--features account`) and carries ITS declaration (account/provider.json: it asks for
# the key); where it has not, the dist carries the public part and the tree's declaration (no key). The program and the
# declaration come from the same choice, and a half (one without the other) or a pair that disagrees stops here.
gmo_features=
gmo_declared="$gmo/provider.json"
if [ -z "$absent" ] && [ -e "$gmo_src/account" ]; then
    if [ ! -f "$gmo_src/account/mod.rs" ] || [ ! -f "$gmo_src/account/provider.json" ]; then
        echo "make-dist: the account part of gmo-fx ($gmo_src/account) needs both mod.rs and provider.json" >&2
        exit 1
    fi
    gmo_features="--features account"
    gmo_declared="$gmo_src/account/provider.json"
fi
if [ -z "$absent" ]; then
    if [ -n "$gmo_features" ] && ! grep -q '"params"' "$gmo_declared"; then
        echo "make-dist: gmo-fx is built with its account part but $gmo_declared asks for no key (no params)" >&2
        exit 1
    fi
    if [ -z "$gmo_features" ] && grep -q '"params"' "$gmo_declared"; then
        echo "make-dist: gmo-fx is built without its account part but $gmo_declared asks for a key (params)" >&2
        exit 1
    fi
fi
# With --connectors-dir: what the sources have to agree with, before anything is built.
if [ -n "$connectors_dir" ]; then
    for name in gmo-fx gmo-coin; do
        declared="$root/examples/provider-$name/provider.json"
        if [ ! -f "$declared" ]; then
            echo "make-dist: the declaration examples/provider-$name/provider.json is not in this tree" >&2
            exit 1
        fi
        if [ -f "$connectors_dir/provider-$name/provider.json" ] && ! cmp -s "$declared" "$connectors_dir/provider-$name/provider.json"; then
            echo "make-dist: $connectors_dir/provider-$name/provider.json is not the declaration of this tree (examples/provider-$name/provider.json)" >&2
            exit 1
        fi
        shipped="$declared"
        [ "$name" != gmo-fx ] || shipped="$gmo_declared"
        declared_version=$(sed -n 's/^[[:space:]]*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$shipped" | head -n 1)
        case "$name" in gmo-fx) src_dir=$gmo_src ;; *) src_dir=$gmo_coin_src ;; esac
        cargo_version=$(sed -n '/^\[package\]/,/^\[/{s/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p;}' "$src_dir/Cargo.toml" | head -n 1)
        if [ -z "$declared_version" ] || [ "$declared_version" != "$cargo_version" ]; then
            echo "make-dist: $name: the version of $src_dir/Cargo.toml (${cargo_version:-none}) is not the declaration's (${declared_version:-none})" >&2
            exit 1
        fi
    done
    if git -C "$connectors_dir" rev-parse --show-toplevel >/dev/null 2>&1 && [ -n "$(git -C "$connectors_dir" status --porcelain -- .)" ]; then
        echo "make-dist: $connectors_dir has changes; commit or remove them first" >&2
        exit 1
    fi
fi
# What the dist does not carry (empty: all carried).
not_included=
if [ -n "$without_connectors" ]; then
    not_included="gmo-fx, gmo-coin"
fi

build_id=$(git -C "$root" rev-parse HEAD)
# The binary carries the source paths of its dependencies (in panic messages), which sit under the
# builder's home: they are written as /cargo/… and /home/… instead (the later flag wins, so the
# registry goes to /cargo). CARGO_ENCODED_RUSTFLAGS, not RUSTFLAGS, because a home may hold a space.
# Either variable replaces the `rustflags` of a cargo config, as cargo defines.
us=$(printf '\037')
flags=${CARGO_ENCODED_RUSTFLAGS:-$(printf '%s' "${RUSTFLAGS:-}" | tr -s ' ' "$us")}
flags="${flags:+$flags$us}--remap-path-prefix=$HOME=/home$us--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
export CARGO_ENCODED_RUSTFLAGS="$flags"
# shellcheck disable=SC2086 # two words or none
cargo build --release --locked -p qrp-cli $features --manifest-path "$root/Cargo.toml"
if [ -z "$not_included" ]; then
    # shellcheck disable=SC2086 # two words or none
    cargo build --release --locked $gmo_features --manifest-path "$gmo_src/Cargo.toml"
    cargo build --release --locked --manifest-path "$gmo_coin_src/Cargo.toml"
fi
rm -rf "$root/frontend/dist"
npm ci --prefix "$root/frontend" --no-audit --no-fund
npm run --prefix "$root/frontend" build

mkdir -p "$out"
cp "${CARGO_TARGET_DIR:-$root/target}/release/quantsdig" "$out/quantsdig"
cp "${CARGO_TARGET_DIR:-$root/target}/release/qrp" "$out/qrp"
cp -R "$root/frontend/dist" "$out/web"
if [ -z "$not_included" ]; then
    cp "${CARGO_TARGET_DIR:-$gmo_src/target}/release/qrp-provider-gmo-fx" "$out/qrp-provider-gmo-fx"
    mkdir -p "$out/plugins/gmo-fx"
    cp "$gmo_declared" "$out/plugins/gmo-fx/provider.json"
    cp "${CARGO_TARGET_DIR:-$gmo_coin_src/target}/release/qrp-provider-gmo-coin" "$out/qrp-provider-gmo-coin"
    mkdir -p "$out/plugins/gmo-coin"
    cp "$gmo_coin/provider.json" "$out/plugins/gmo-coin/provider.json"
else
    printf 'connectors not included: %s\n' "$not_included" > "$out/connectors-not-included.txt"
fi
# Without the PR links: they carry the repository's address, and a dist goes outside it.
node "$root/scripts/release-notes.mjs" changelog --no-pr-links --out "$out/CHANGELOG.md"
# The licences of what the binaries and the screen are built from (after the builds: the
# crates' sources and frontend/node_modules are read).
if [ -n "$connectors_dir" ]; then
    node "$root/scripts/third-party-notices.mjs" --out "$out/THIRD-PARTY-NOTICES.txt" --connectors-dir "$connectors_dir" --connector-source "gmo-fx=$gmo_src" --connector-source "gmo-coin=$gmo_coin_src"
elif [ -z "$not_included" ]; then
    node "$root/scripts/third-party-notices.mjs" --out "$out/THIRD-PARTY-NOTICES.txt"
else
    node "$root/scripts/third-party-notices.mjs" --out "$out/THIRD-PARTY-NOTICES.txt" --without-connectors
fi
# How to write a provider of one's own, for the person and their AI (docs/provider-guide/README.md §8).
if [ -n "$public_commit" ]; then
    node "$root/scripts/provider-kit.mjs" build --out "$out/provider-kit" --public-commit "$public_commit"
else
    node "$root/scripts/provider-kit.mjs" build --out "$out/provider-kit"
fi
# The terms of use (LICENSE) and the data-handling document (PRIVACY) made from docs/legal/terms.md and privacy.md,
# directly under the root as the notices are;
# the desktop app bundles this dist, so they reach its installer too. A dist without them stops here.
node "$root/scripts/legal-docs.mjs" copy "$out"
node "$root/scripts/legal-docs.mjs" check "$out"
# The Features a distribution carries (runtime.md 1.5): the definitions of samples/features/,
# saved by the desktop app at its first start. The sample Strategies are not carried.
if ls "$root/samples/features"/*.json >/dev/null 2>&1; then
    mkdir -p "$out/samples/features"
    cp "$root/samples/features"/*.json "$out/samples/features/"
fi
if [ -n "$with_demo" ]; then
    # The Data Plane the dist's `install` places (runtime.md 1.6), in the format of this build.
    cargo run --release --locked -p qrp-data --example make_demo --manifest-path "$root/Cargo.toml" -- "$out/demo"
fi
printf '%s\n' "$build_id" > "$out/BUILD_ID"
if [ -n "$connectors_dir" ]; then
    # What the dist carries of the connectors, written down (connectors.json) and checked against the dist itself.
    set -- record "$out" --host-build "$build_id" --connectors-dir "$connectors_dir"
    [ "$gmo_from" = dir ] || set -- "$@" --from-tree "gmo-fx=$gmo_src"
    [ "$coin_from" = dir ] || set -- "$@" --from-tree "gmo-coin=$gmo_coin_src"
    [ "$gmo_from" != overlay ] || set -- "$@" --overlay "gmo-fx=$connectors_dir/provider-gmo-fx"
    [ -z "$connector_sources" ] || set -- "$@" --sources "$connector_sources"
    node "$root/scripts/dist-check.mjs" "$@"
    node "$root/scripts/dist-check.mjs" check "$out" --require gmo-fx,gmo-coin --build-id "$build_id"${connector_sources:+ --require-sources}
fi
echo "make-dist: $out (build $build_id)"
[ -z "$not_included" ] || echo "make-dist: connectors not included: $not_included (made with --without-connectors; not for the installer)" >&2
