#!/bin/sh
# Build the image of the public demo from this checkout, on Linux/amd64.
# Usage: deploy/web-demo/build.sh [tag]   (default tag: qd-web-demo:<commit>)
# The release is built on the machine that runs this (glibc 2.39 = ubuntu 24.04, as the image).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
cd "$root"
# BUILD_ID: QDS_BUILD_ID if set (a 40-digit commit; another word is taken as a label for a build to try, with a line);
# else the commit of this checkout, but only when this tree is the root of its own git repository (real paths compared,
# so a symlink does not matter, and an unpacked archive placed inside some other repository does not take that
# repository's commit). Otherwise stop: an unknown BUILD_ID cannot be traced later.
commit=${QDS_BUILD_ID:-}
if [ -z "$commit" ]; then
  real=$(pwd -P)
  top=$(git -C "$real" rev-parse --show-toplevel 2>/dev/null || true)
  if [ -n "$top" ] && [ "$(cd "$top" && pwd -P)" = "$real" ]; then
    commit=$(git -C "$real" rev-parse HEAD)
  else
    echo "build.sh: this tree is not the root of a git checkout; set QDS_BUILD_ID=<the version being built>" >&2
    exit 1
  fi
else
  # A value that is not a 40-digit commit goes on with a line (a label such as `rehearsal` is for trying a build); one that
  # cannot be one word stops here, before the build.
  . "$here/build-id.sh"
  qds_check_build_id "$commit" || exit 1
fi
tag=${1:-qd-web-demo:$(printf '%.12s' "$commit")}
target=${CARGO_TARGET_DIR:-target}
cargo build --release --locked -p qrp-cli --bin quantsdig
(cd frontend && npm ci && npm run build)
rm -rf "$here/dist"
mkdir -p "$here/dist"
cp "$target/release/quantsdig" "$here/dist/"
cp -r frontend/dist "$here/dist/web"
# The page says it is the public demo before its first call: the screens leave out the calls the demo refuses (403).
sed -i 's|<head>|<head><meta name="qrp-public-demo" content="1">|' "$here/dist/web/index.html"
grep -q 'name="qrp-public-demo"' "$here/dist/web/index.html"
# The invented stocks (demo/, runtime.md 1.6) and the Features a dist carries (samples/features/):
# `serve-demo` places them at its start, beside the made-up pair (1.6.3).
cargo run --release --locked -p qrp-data --example make_demo -- "$here/dist/demo"
mkdir -p "$here/dist/samples/features"
cp samples/features/*.json "$here/dist/samples/features/"
echo "$commit" > "$here/dist/BUILD_ID"
# QDS_NO_DOCKER=1 stops here: the dist is in deploy/web-demo/dist (no docker needed to build, start and check it).
if [ -n "${QDS_NO_DOCKER:-}" ]; then echo "$here/dist"; exit 0; fi
docker build --platform linux/amd64 -t "$tag" "$here"
echo "$tag"
