# Windows and Android builds of a release, without GitHub Actions (see release/build.sh).
# x86-64: the Android NDK has no Linux ARM build (on an Apple Silicon Mac, Docker runs it
# through Rosetta).
FROM --platform=linux/amd64 rust:1-bookworm

# Windows: cargo-xwin cross-compiles with clang-cl and lld-link against Microsoft's CRT and SDK,
# downloaded at the first build (Microsoft's license: XWIN_ACCEPT_LICENSE below).
RUN apt-get update && apt-get install -y --no-install-recommends \
        clang lld llvm cmake ninja-build nasm unzip \
    && rm -rf /var/lib/apt/lists/*
RUN rustup target add x86_64-pc-windows-msvc aarch64-linux-android x86_64-linux-android \
    && cargo install --locked cargo-xwin cargo-ndk
ENV XWIN_ACCEPT_LICENSE=1 XWIN_CACHE_DIR=/cache/xwin
# GPUI's Windows shaders are compiled by Microsoft's fxc, run here through Wine (see windows.sh).
# It comes with the Windows SDK's NuGet package.
RUN apt-get update && apt-get install -y --no-install-recommends wine wine64 \
    && rm -rf /var/lib/apt/lists/* \
    && curl -fsSL -o /tmp/sdk.zip https://www.nuget.org/api/v2/package/Microsoft.Windows.SDK.CPP \
    && mkdir /opt/fxc \
    && unzip -j -q /tmp/sdk.zip 'c/bin/*/x64/fxc.exe' 'c/bin/*/x64/d3dcompiler_47.dll' -d /opt/fxc \
    && rm /tmp/sdk.zip
ENV WINEDEBUG=-all WINEPREFIX=/cache/wine

# Android: the JDK the CI uses (21), the SDK's command line tools and the NDK. Gradle fetches
# the platform and build tools it needs itself (licenses accepted here).
COPY --from=eclipse-temurin:21-jdk /opt/java/openjdk /opt/java
ENV JAVA_HOME=/opt/java ANDROID_HOME=/opt/android
ENV PATH=$JAVA_HOME/bin:$ANDROID_HOME/cmdline-tools/latest/bin:$PATH
RUN curl -fsSL -o /tmp/tools.zip \
        https://dl.google.com/android/repository/commandlinetools-linux-13114758_latest.zip \
    && mkdir -p $ANDROID_HOME/cmdline-tools \
    && unzip -q /tmp/tools.zip -d $ANDROID_HOME/cmdline-tools \
    && mv $ANDROID_HOME/cmdline-tools/cmdline-tools $ANDROID_HOME/cmdline-tools/latest \
    && rm /tmp/tools.zip \
    && yes | sdkmanager --licenses >/dev/null \
    && ndk=$(sdkmanager --list 2>/dev/null | grep -o 'ndk;[0-9.]*' | sort -V | tail -1) \
    && sdkmanager "$ndk" \
    && ln -s $ANDROID_HOME/ndk/* /opt/ndk
ENV ANDROID_NDK_HOME=/opt/ndk
