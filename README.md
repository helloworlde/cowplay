<img src="docs/media/cowplay.png" alt="CowPlay 图标" width="80" height="80">

# CowPlay

**在车机浏览器里使用无线 CarPlay。**

CowPlay 是开源的无线 CarPlay 接收端。iPhone 通过蓝牙和 Wi-Fi 连接接收端，车机浏览器显示 CarPlay 画面并传回触控操作，让你在屏幕上打开地图、音乐和其他 CarPlay 应用，无需给车机安装应用。

主要适配中兴 F50 / MU300 OpenWrt，也提供 Linux x86_64 和 ARM64 安装包，包含 64 位树莓派系统。当前提供开发预发布（Pre-release），欢迎测试和反馈。

[官网](https://cowplay.hellowood.dev/) · [快速上手](#快速上手) · [下载](https://github.com/helloworlde/cowplay/releases) · [功能截图](#功能截图) · [文档](#文档)

[![Release](https://img.shields.io/github/v/release/helloworlde/cowplay?include_prereleases&label=release)](https://github.com/helloworlde/cowplay/releases)
[![License](https://img.shields.io/github/license/helloworlde/cowplay?color=345dcc)](LICENSE)

## 可以做什么

### 在车机屏幕上使用 CarPlay

- **无线连接与触控。** 在浏览器里显示 iPhone 的 CarPlay 界面，使用点击和滑动操作应用；侧边控制栏提供全屏、重连、返回和 Siri 入口。
- **看清连接进度。** 页面依次显示蓝牙、Wi-Fi、CarPlay 和画面的状态，连接未完成时可以查看原因、重新连接或停止等待。
- **记住屏幕偏好。** 为不同浏览器分别保存画面设置和控制栏位置，同一时间在一块屏幕上显示 CarPlay。

### 调整画面，管理 iPhone

- **选择画质。** 提供自动、流畅、清晰和自定义档位，可调整分辨率、帧率上限与编码方式，适配屏幕尺寸和浏览器能力。
- **保存多台 iPhone。** 添加手机、设置首选、选择连接或切换到另一台已保存的手机，无需每次重新配对。
- **自动连接与手动停止。** 打开车机页面后尝试连接已保存的 iPhone；手动断开会保留配对，等待你再次选择连接。

### 用手机管理 CowPlay

- **手机控制台。** 从手机查看连接状态，连接或切换 iPhone、调整画质，并运行连接检查。
- **接收端管理。** OpenWrt 通过 LuCI 管理服务、访问码、证书和软件更新；普通 Linux 提供独立管理页。

**Tesla 扩展（实验）**：提供车辆蓝牙配对、状态读取和受授权的空调控制，并探索通过 CarPlay Ultra 展示车辆信息。入口位于「设置 → Tesla 车辆」，当前范围见[项目状态](docs/STATUS.md)。

音频、通话与 Siri、双手机切换和长期稳定性仍在测试中，声音效果还取决于浏览器与声音路由。各平台的已知限制见[项目状态](docs/STATUS.md)。

## 功能截图

### CarPlay 应用首页

![CowPlay 在浏览器中显示 CarPlay 应用首页，左侧提供控制栏](docs/media/carplay.png)

树莓派连接 iPhone X 的演示画面，仅展示应用入口。

### 连接进度与画面设置

| 连接进度 | 画面设置 |
| --- | --- |
| ![演示连接页：显示蓝牙、Wi-Fi、CarPlay 与画面四个阶段](docs/media/connection.png) | ![演示设置页：选择自动、流畅、清晰或自定义画质](docs/media/picture.png) |

### 手机控制台

<img src="docs/media/phone.png" alt="演示手机控制台：连接 iPhone、查看状态和调整画质" width="300">

连接页、设置页和手机控制台使用演示数据；界面会随开发版本调整。

## 快速上手

### 1. 准备设备和连接资料

你需要一台支持无线 CarPlay 的 iPhone、一台运行 CowPlay 的接收端，以及能够访问接收端网络的车机浏览器。

| 接收端 | 系统与硬件要求 | 安装说明 |
| --- | --- | --- |
| 中兴 F50 / MU300 | OpenWrt 25.12.6、`aarch64_generic`、厂商 5.4 内核 | [OpenWrt 安装](docs/INSTALL-OPENWRT.md) |
| Linux PC | x86_64 或 ARM64、系统 BlueZ、支持经典蓝牙的适配器及已配置的 Wi-Fi 热点 | [Linux 安装](docs/LINUX.md) |
| 树莓派 | 64 位 Linux 系统，满足上述 Linux 蓝牙和热点要求 | [ARM64 安装](docs/LINUX.md) |

车机浏览器需要支持 WebCodecs 的 H.264 解码，并通过可信 HTTPS 地址访问 CowPlay。Linux / 树莓派的完整无线连接仍处于测试阶段；不同车机的浏览器能力也有差异。

安装前还需准备：

- **合法持有的 CarPlay 配件身份文件**：用于接收端与 iPhone 认证，软件包不附带这类文件。
- **可用的 Wi-Fi 热点**：供 iPhone 和车机访问接收端，安装器不会代你配置热点。
- **可信 HTTPS 地址和对应证书**：浏览器需要信任该证书；具体配置见对应平台的安装说明。

### 2. 安装并启动接收端

#### F50 / MU300 OpenWrt

从 [GitHub Releases](https://github.com/helloworlde/cowplay/releases) 选择开发预发布，按[命令行安装步骤](docs/INSTALL-OPENWRT.md#命令行首次安装)安装同一版本的 `cowplay` 和 `luci-app-cowplay`。只有 LuCI 页面时，也可以使用[网页安装步骤](docs/INSTALL-OPENWRT.md#首次安装只有-luci-软件包页时)。

安装后打开 LuCI「服务 → CowPlay」，按说明配置配件身份、热点信息和 HTTPS 证书，再启动服务。MU300 蓝牙由 CowPlay 初始化，无需另装 BlueZ。后续通过 LuCI 更新，保留配置与配对。使用镜像时，在「系统 → 安装与升级」的「更新主机」填写域名，按[发布说明](docs/RELEASES.md#cloudflare-与自建更新源)选择渠道。

#### Linux / 64 位树莓派

从 [GitHub Releases](https://github.com/helloworlde/cowplay/releases) 下载对应架构的 `cowplay-<版本>-linux-x86_64.tar.gz` 或 `cowplay-<版本>-linux-arm64.tar.gz`，按 [Linux 安装说明](docs/LINUX.md)核验签名和文件后，解压并运行：

```sh
sudo sh ./install.sh
```

参照包内示例配置系统蓝牙、配件身份、热点和 HTTPS，再启动 CowPlay。安装器不会自动启用或启动服务。

### 3. 打开车机页面，配对 iPhone

1. **打开 CowPlay。** 将车机连接到接收端所在网络，用浏览器打开已配置的 HTTPS 地址下的 `/car` 页面。首次访问可设置六位访问码，也可选择不设置；已设码的设备按提示输入即可。
2. **让 iPhone 加入网络。** 打开 iPhone 的蓝牙和 Wi-Fi，按车机页面提示扫描「加入 Wi-Fi」，再扫描「打开配对页」。
3. **确认配对与 CarPlay。** 在配对页点「开始配对」，从附近列表选择 iPhone；F50 也可在 iPhone「设置 → 蓝牙」中选择页面显示的接收端名称。核对两边的六位数字并确认配对，iPhone 提示时选择「使用 CarPlay」。
4. **开始使用。** 连接完成后，车机页面进入 CarPlay。侧边控制栏可打开设置、切换 iPhone 和进入全屏；以后使用时保持 iPhone 蓝牙和 Wi-Fi 开启，并打开车机页面。

手机可打开同一 HTTPS 地址下的 `/phone` 使用控制台。连接停在某一步时，展开页面的「日志与调试信息」查看原因；已保存的手机可以直接重新连接。

## 文档

| 想了解什么 | 入口 |
| --- | --- |
| 安装、首次配置和更新 | [F50 / OpenWrt](docs/INSTALL-OPENWRT.md) · [Linux / 树莓派](docs/LINUX.md) |
| 哪些功能还在开发 | [项目状态与已知限制](docs/STATUS.md) |
| Tesla 车辆配对与管理 | [设置说明](docs/INSTALL-OPENWRT.md#tesla-管理入口) |
| 项目如何组织 | [架构与模块](docs/ARCHITECTURE.md) |
| 构建安装包、签名和恢复 | [发布说明](docs/RELEASES.md) |

遇到问题或有改进建议，可以在 [Issues](https://github.com/helloworlde/cowplay/issues) 中说明设备型号、系统版本、CowPlay 版本和复现步骤。分享日志前移除个人信息和凭据。

## 从源码构建

需要 Rust、Node.js 24 和 npm。在仓库根目录执行：

```sh
npm ci --prefix web
npm run build --prefix web
cargo build --release --locked
cargo test --workspace --locked
```

前端资源会嵌入 Rust 程序，修改页面后需要先构建前端。构建 F50 APK 还需 Docker/OrbStack 和 Python 3：

```sh
make init
make build
```

更多构建目标见 `make help`，模块说明见[架构文档](docs/ARCHITECTURE.md)。

## 许可与致谢

CowPlay 使用 [GPL-3.0-only](LICENSE) 许可证。第三方来源和许可见 [NOTICE.md](NOTICE.md)。

项目基于 Lasse Heitgres 的 [LIVI](https://github.com/f-io/LIVI)，感谢其开放的实现。
