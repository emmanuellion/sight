#!/bin/sh
# sight.exe and sight-terminal.exe into $1, cross-compiled in release/Dockerfile's image.
set -eu
out=$1
t=x86_64-pc-windows-msvc
cargo xwin build --release --target $t --bin client
# GPUI compiles its shaders in its build script only when that runs on Windows: elsewhere the
# app fails to build for want of them. Compiled here with fxc (through Wine), as GPUI would,
# into GPUI's build folder, then the build goes on.
if ! cargo xwin build --release --target $t --bin app --features app 2>/dev/null; then
  gpui=$(find /usr/local/cargo/registry/src -maxdepth 2 -name 'gpui-[0-9]*' -type d | sort -V | tail -1)
  hlsl=/tmp/hlsl # a copy: the registry is not ours to write in
  mkdir -p $hlsl && cp "$gpui"/src/platform/windows/*.hlsl $hlsl/
  for dir in /target/$t/release/build/gpui/*/out; do
    [ -f "$dir/shaders_bytes.rs" ] && continue
    rs=$dir/shaders_bytes.rs.part
    : > "$rs"
    shader() { # module, file
      for stage in vertex:vs:VERTEX fragment:ps:FRAGMENT; do
        IFS=: read -r name kind upper <<STAGE
$stage
STAGE
        const=$(echo "$1" | tr a-z A-Z)_${upper}_BYTES
        # From the shaders' folder: fxc finds their includes there, Wine maps relative paths.
        (cd "$hlsl" && wine /opt/fxc/fxc.exe /nologo /T ${kind}_4_1 /E "$1_$name" \
          /Fh "$1_$kind.h" /Vn "$const" /O3 "$2" >/dev/null)
        printf 'const %s: &[u8] = &' "$const" >> "$rs"
        sed -n '/const BYTE/,/};/p' "$hlsl/$1_$kind.h" | sed 1d | tr '{}' '[]' >> "$rs"
      done
    }
    for m in quad shadow path_rasterization path_sprite underline monochrome_sprite polychrome_sprite; do
      shader $m shaders.hlsl
    done
    shader emoji_rasterization color_text_raster.hlsl
    mv "$rs" "$dir/shaders_bytes.rs"
  done
  cargo xwin build --release --target $t --bin app --features app
fi
cp /target/$t/release/app.exe "$out/sight.exe"
cp /target/$t/release/client.exe "$out/sight-terminal.exe"
