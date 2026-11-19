#!/bin/sh
# A release built on this Mac, without GitHub Actions: the same 5 files as the CI, in dist/<tag>/,
# then published on GitHub (the tag must be pushed already).
#   release/build.sh v0.8.0            build and publish
#   release/build.sh v0.8.0 --no-publish
# Needs: rustup (brew install rustup), Docker (Windows and Android are built in release/Dockerfile).
set -eu
tag=$1
cd "$(dirname "$0")/.."
out=dist/$tag
mkdir -p "$out"
# The tag's code, not whatever the working tree holds.
[ "$(git rev-parse HEAD)" = "$(git rev-parse "$tag^{commit}")" ] && git diff --quiet HEAD -- src android assets Cargo.toml Cargo.lock \
  || { echo "Check out $tag with a clean tree first." >&2; exit 1; }

# Mac: rustup's cargo (Homebrew's Rust has no Intel target). Tests here, like the CI.
export PATH=/opt/homebrew/opt/rustup/bin:$PATH
cargo test --release --features video
sh release/mac.sh
mv voix.dmg voix-terminal.dmg "$out/"

# Windows and Android, in Docker. Downloads and build caches kept in volumes between releases.
docker build --platform linux/amd64 -t voix-release release
docker run --rm --platform linux/amd64 \
  -v "$PWD":/src -w /src \
  -v voix-release-cargo:/usr/local/cargo/registry \
  -v voix-release-target:/target -e CARGO_TARGET_DIR=/target \
  -v voix-release-cache:/cache \
  -v voix-release-gradle:/root/.gradle \
  voix-release sh -euc "
    sh release/windows.sh $out
    cargo ndk -P 26 -t arm64-v8a -t x86_64 --link-libcxx-shared -o android/src/main/jniLibs build --release -p voix-android
    cd android && bash gradlew --no-daemon assembleDebug
    cp build/outputs/apk/debug/voix-debug.apk ../$out/voix.apk
  "
ls -l "$out"

[ "${2:-}" = --no-publish ] && exit 0
gh release create "$tag" "$out"/voix.exe "$out"/voix-terminal.exe "$out"/voix.dmg \
  "$out"/voix-terminal.dmg "$out"/voix.apk --generate-notes
