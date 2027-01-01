#!/usr/bin/env bash
# 编译「临时分享」安卓 App（不依赖 Gradle，只用 build-tools 与 JDK）
set -euo pipefail

ROOT=$(cd "$(dirname "$0")" && pwd)
SDK=${ANDROID_SDK:-/opt/android-sdk}
AJ=$SDK/android-34/android.jar
BT=$SDK/android-14

if [ ! -f "$AJ" ] || [ ! -x "$BT/aapt2" ]; then
  echo "缺少 Android SDK：需要 $AJ 和 $BT/aapt2（可用 ANDROID_SDK 指定 SDK 目录）" >&2
  exit 1
fi

B=$ROOT/build
rm -rf "$B"
mkdir -p "$B/gen" "$B/classes" "$B/dex"

# 1. 资源编译 + 链接，生成 R.java 与基础 APK
"$BT/aapt2" compile --dir "$ROOT/res" -o "$B/res.zip"
"$BT/aapt2" link -o "$B/base.apk" -I "$AJ" \
  --manifest "$ROOT/AndroidManifest.xml" "$B/res.zip" --java "$B/gen" \
  --version-code 1 --version-name 1.0 --min-sdk-version 24 --target-sdk-version 34

# 2. Java 编译
find "$ROOT/src" "$B/gen" -name '*.java' > "$B/sources.txt"
javac -source 8 -target 8 -encoding UTF-8 -Xlint:-options \
  -cp "$AJ" -d "$B/classes" @"$B/sources.txt"

# 3. dex
CLASSES=$(find "$B/classes" -name '*.class')
java -cp "$BT/lib/d8.jar" com.android.tools.r8.D8 --lib "$AJ" --release --min-api 24 \
  --output "$B/dex" $CLASSES

# 4. 打包 + 对齐 + 签名
cp "$B/base.apk" "$B/unsigned.apk"
(cd "$B/dex" && zip -q "$B/unsigned.apk" classes.dex)
zipalign -f 4 "$B/unsigned.apk" "$B/aligned.apk"

# 签名密钥口令从环境变量 KS_PASS 读取（不要写死提交到仓库）
KS="$ROOT/keystore/tempshare.keystore"
KS_PASS=${KS_PASS:-change-me-keystore}
if [ ! -f "$KS" ]; then
  keytool -genkeypair -keystore "$KS" -alias tempshare -keyalg RSA -keysize 2048 -validity 10000 \
    -storepass "$KS_PASS" -keypass "$KS_PASS" -dname "CN=Temp Share, O=Temp Share, C=CN"
fi
apksigner sign --ks "$KS" --ks-key-alias tempshare \
  --ks-pass "pass:$KS_PASS" --key-pass "pass:$KS_PASS" \
  --out "$ROOT/temp-share.apk" "$B/aligned.apk"

apksigner verify --verbose "$ROOT/temp-share.apk" | head -6
ls -lh "$ROOT/temp-share.apk"
