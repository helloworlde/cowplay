#!/bin/sh
# First installation from the published, signed OpenWrt APK repository.
set -eu
umask 077

fail() { printf 'CowPlay: %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" -eq 0 ] || fail '请以 root 运行。'
[ -f /etc/openwrt_release ] || fail '此安装入口适用于 OpenWrt。'
grep -qx "DISTRIB_RELEASE='25.12.6'" /etc/openwrt_release || fail '当前安装包适用于 OpenWrt 25.12.6。'
[ "$(cat /etc/apk/arch)" = aarch64_generic ] || fail '当前安装包适用于 aarch64_generic。'
for tool in apk wget sha256sum mktemp cmp; do
    command -v "$tool" >/dev/null 2>&1 || fail "缺少系统工具：$tool"
done
if apk info -e cowplay >/dev/null 2>&1 || apk info -e luci-app-cowplay >/dev/null 2>&1; then
    fail '检测到已有安装，请通过 LuCI「服务 → CowPlay」更新。'
fi

repo='https://github.com/helloworlde/cowplay/releases/download/v0.0.2-r8'
fingerprint='5f926239adc2029a33ed58c6e7e2107dcc424fb7e8133cdbdcb777e5f1a8b40f'
work=$(mktemp -d /tmp/cowplay-install.XXXXXX)
trap 'rm -rf "$work"' EXIT HUP INT TERM

printf '%s\n' '下载并校验发布公钥……'
wget -O "$work/cowplay-release.pem" "$repo/release-key.pem"
printf '%s  %s\n' "$fingerprint" "$work/cowplay-release.pem" | sha256sum -c -

key=/etc/apk/keys/cowplay-release.pem
feed=/etc/apk/repositories.d/cowplay.list
printf '%s\n' "$repo/packages.adb" > "$work/cowplay.list"
if [ -e "$key" ] && ! cmp -s "$key" "$work/cowplay-release.pem"; then
    fail '已有发布公钥不同，已停止；请先核对现有安装来源。'
fi
if [ -e "$feed" ] && ! cmp -s "$feed" "$work/cowplay.list"; then
    fail '已有 CowPlay 软件源不同，已停止；请先核对现有安装来源。'
fi

printf '%s\n' '配置 CowPlay 签名软件源……'
mkdir -p /etc/apk/keys /etc/apk/repositories.d
cp "$work/cowplay-release.pem" "$key"
cp "$work/cowplay.list" "$feed"
chmod 644 "$key" "$feed"
apk update

printf '%s\n' '安装 CowPlay 与 LuCI 页面……'
apk add cowplay luci-app-cowplay
printf '%s\n' 'CowPlay 安装完成。请在 LuCI「服务 → CowPlay」完成配置。'
