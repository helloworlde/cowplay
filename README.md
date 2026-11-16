# CowPlay

**在车机浏览器里使用无线 CarPlay。**

[官网](https://cowplay.hellowood.dev/) · [安装](#安装) · [下载](https://github.com/helloworlde/cowplay/releases)

[![Release](https://img.shields.io/github/v/release/helloworlde/cowplay?include_prereleases&label=release)](https://github.com/helloworlde/cowplay/releases)
[![License](https://img.shields.io/github/license/helloworlde/cowplay?color=345dcc)](LICENSE)

## 功能截图

![CowPlay 在车机浏览器中显示 CarPlay 应用首页与侧边控制栏](docs/media/carplay.png)

| 连接进度 | 画面设置 |
| --- | --- |
| ![演示连接页：蓝牙、Wi-Fi、CarPlay 与画面连接阶段](docs/media/connection.png) | ![演示画面设置：自动、流畅、清晰与自定义画质](docs/media/picture.png) |

CarPlay 图为树莓派连接 iPhone X 的演示画面；连接页和设置页使用演示数据。

## 项目介绍

CowPlay 是开源的无线 CarPlay 接收端。iPhone 通过蓝牙和 Wi-Fi 连接接收端，车机浏览器显示画面并传回触控，无需给车机安装应用。

- **无线投屏与触控**：在车机屏幕上使用 CarPlay，提供全屏、重连和 Siri 入口。
- **连接状态**：显示蓝牙、Wi-Fi、CarPlay 和画面进度，支持停止与重连。
- **画面设置**：选择自动、流畅、清晰或自定义画质，为不同屏幕保存偏好。
- **多台 iPhone**：保存配对、设置首选、连接与切换手机。
- **手机管理**：查看状态、切换 iPhone、调整画质和运行连接检查。

主要适配中兴 F50 / MU300 OpenWrt，也提供 Linux x86_64、ARM64 与 64 位树莓派安装包。当前为开发预发布；音频、通话、Siri、双手机切换和长期稳定性仍在测试。Tesla 扩展为实验功能，范围见[项目状态](docs/STATUS.md)。

## 安装

需要支持无线 CarPlay 的 iPhone、接收端、已配置的 Wi-Fi 热点、合法持有的 CarPlay 配件身份，以及可信 HTTPS 地址与证书。车机浏览器需支持 WebCodecs H.264 解码。

### F50 / MU300 OpenWrt

适用于 OpenWrt 25.12.6、`aarch64_generic`、厂商 5.4 内核。首次安装以 root 执行一行命令，脚本校验发布公钥、配置软件源并安装：

```sh
sh -c 'code=$(wget -O- https://cowplay.hellowood.dev/install.sh) && sh -c "$code"'
```

MU300 蓝牙由 CowPlay 初始化，无需另装 BlueZ。打开 LuCI「服务 → CowPlay」完成首次配置并启动服务，之后从该页面更新。[完整安装与配置](docs/INSTALL-OPENWRT.md) · [没有终端时安装](docs/INSTALL-OPENWRT.md#首次安装只有-luci-软件包页时)

### Linux / 64 位树莓派

从 [Releases](https://github.com/helloworlde/cowplay/releases) 下载对应架构的 Linux 安装包，按 [Linux 安装说明](docs/LINUX.md#从-github-安装)核验签名和文件，解压后执行：

```sh
sudo sh ./install.sh
```

按安装说明配置系统蓝牙、热点、配件身份与 HTTPS，再启动服务；安装器不会自动启用或启动服务。

### 连接 iPhone

打开接收端 HTTPS 地址下的 `/car`，按页面提示让 iPhone 加入 Wi-Fi 并配对蓝牙，在 iPhone 上确认「使用 CarPlay」。手机控制台位于 `/phone`。

[安装与更新](docs/INSTALL-OPENWRT.md) · [Linux / 树莓派](docs/LINUX.md) · [已知限制](docs/STATUS.md) · [反馈问题](https://github.com/helloworlde/cowplay/issues)

## 开发

需要 Rust、Node.js 24 和 npm。在仓库根目录执行：

```sh
npm ci --prefix web
npm run build --prefix web
cargo build --release --locked
cargo test --workspace --locked
```

前端资源嵌入 Rust 程序，修改页面后先构建前端。F50 APK 构建使用 `make init && make build`，另需 Docker/OrbStack 和 Python 3。[架构说明](docs/ARCHITECTURE.md) · [安装包构建与发布](docs/RELEASES.md)

## License

[GPL-3.0-only](LICENSE)。项目基于 Lasse Heitgres 的 [LIVI](https://github.com/f-io/LIVI)，第三方来源与许可见 [NOTICE.md](NOTICE.md)。
