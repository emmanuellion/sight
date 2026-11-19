#!/bin/sh
# voix.dmg and voix-terminal.dmg, universal (Apple Silicon and Intel), in the current folder.
# Run from the repository on a Mac with rustup (the CI's mac job, and release/build.sh).
set -eu
export MACOSX_DEPLOYMENT_TARGET=12.3 # ScreenCaptureKit (screen sharing)
for t in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release --bin client --target $t
  cargo build --release --bin app --features app --target $t
done
rm -rf voix.iconset dist-app dist-term
mkdir voix.iconset
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon-mac.png --out voix.iconset/icon_${s}x${s}.png >/dev/null
  sips -z $((s*2)) $((s*2)) assets/icon-mac.png --out voix.iconset/icon_${s}x${s}@2x.png >/dev/null
done
iconutil -c icns voix.iconset -o voix.icns
# bundle <folder> <name> <plist>: an empty <name>.app next to a shortcut to Applications
# (drag-to-install window of the dmg). Returns the bundle's Contents folder.
bundle() {
  c=$1/$2.app/Contents
  mkdir -p $c/MacOS $c/Resources
  cp assets/mac/$3.plist $c/Info.plist
  cp voix.icns $c/Resources/
  ln -s /Applications $1/Applications
  echo $c
}
# One binary for both Apple Silicon and Intel Macs.
universal() {
  lipo -create -output $2 target/aarch64-apple-darwin/release/$1 target/x86_64-apple-darwin/release/$1
}
# Desktop app: its binary is the bundle's executable; ad-hoc signed as a whole.
c=$(bundle dist-app voix app)
universal app $c/MacOS/voix
codesign --force -s - dist-app/voix.app
hdiutil create -volname voix -srcfolder dist-app -ov -format UDZO voix.dmg
# Terminal version: voix-terminal.app opens the client in Terminal, see assets/mac/launcher.
c=$(bundle dist-term voix-terminal terminal)
universal client $c/MacOS/client
install -m 755 assets/mac/launcher $c/MacOS/voix-terminal
hdiutil create -volname voix-terminal -srcfolder dist-term -ov -format UDZO voix-terminal.dmg
rm -rf voix.iconset voix.icns dist-app dist-term
