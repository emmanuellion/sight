#!/bin/sh
# A release built on this Mac, without GitHub Actions: the same 5 files as the CI, in dist/<tag>/,
# then published on GitHub (the tag must be pushed already). Not Linux's two: only the CI makes them.
#   release/build.sh v0.8.0            build and publish
#   release/build.sh v0.8.0 --no-publish
# Needs: rustup (brew install rustup), Docker (Windows and Android are built in release/Dockerfile).
set -eu
tag=$1
cd "$(dirname "$0")/.."
out=dist/$tag
mkdir -p "$out"
# The tag's code, not whatever the working tree holds.
# Untracked files too: a new icon or layout left out of the commit would end up in the build.
[ "$(git rev-parse HEAD)" = "$(git rev-parse "$tag^{commit}")" ] \
  && [ -z "$(git status --porcelain -- src android assets build.rs release .github Cargo.toml Cargo.lock)" ] \
  || { echo "Check out $tag with a clean tree first." >&2; exit 1; }

# Mac: rustup's cargo (Homebrew's Rust has no Intel target). Tests here, like the CI.
export PATH=/opt/homebrew/opt/rustup/bin:$PATH
# The version each build tells the server (build.rs), the same on every platform.
export SIGHT_VERSION="$tag"
cargo test --release --features video
cargo test --release --features app --bin app
sh release/mac.sh
mv sight.dmg sight-terminal.dmg "$out/"

# Windows and Android, in Docker. Downloads and build caches kept in volumes between releases.
# The APK is signed with ~/.android/sight.keystore and ~/.android/sight.pass (copies of the
# ones of the machine that made the key, see android/build.gradle).
[ -f "$HOME/.android/sight.keystore" ] && [ -f "$HOME/.android/sight.pass" ] \
  || { echo "Copy sight.keystore and sight.pass into ~/.android first." >&2; exit 1; }
docker build --platform linux/amd64 -t sight-release release
docker run --rm --platform linux/amd64 \
  -v "$PWD":/src -w /src -e SIGHT_VERSION \
  -v "$HOME/.android":/root/.android:ro \
  -v sight-release-cargo:/usr/local/cargo/registry \
  -v sight-release-target:/target -e CARGO_TARGET_DIR=/target \
  -v sight-release-cache:/cache \
  -v sight-release-gradle:/root/.gradle \
  sight-release sh -euc "
    sh release/windows.sh $out
    cargo ndk -P 26 -t arm64-v8a -t x86_64 --link-libcxx-shared -o android/src/main/jniLibs build --release -p sight-android
    cd android && bash gradlew --no-daemon assembleRelease
    cp build/outputs/apk/release/sight-release.apk ../$out/sight.apk
  "
ls -l "$out"

[ "${2:-}" = --no-publish ] && exit 0
# The CI may have made the release already (it runs on the tag too): then the files are added,
# replacing the CI's.
files="$out/sight.exe $out/sight-terminal.exe $out/sight.dmg $out/sight-terminal.dmg $out/sight.apk"
gh release create "$tag" $files --generate-notes || gh release upload "$tag" $files --clobber
