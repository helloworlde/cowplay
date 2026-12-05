# 构建、签名与发布

首次安装按 [LuCI 安装步骤](INSTALL-OPENWRT.md) 执行。F50 自行访问公开的 GitHub Release，不保存 GitHub 私人令牌。车机和 Tesla 管理入口也列在该文档。

## 版本与检查更新

`packaging/VERSION` 是双 APK 与 Linux 归档的版本源，与 Cargo 版本保持一致；修订号为 0 时标签省略 `-r0`，非零修订使用 `vX.Y.Z-rN`。构建时核对前后端 BUILD_ID 与 PROTOCOL 元数据一致；网页接入不按这些值拦截。

在 LuCI“服务 → CowPlay → 系统 → 安装与升级”选择“正式版”或“开发版（Pre-release）”。正式渠道只接受正式版，开发渠道只接受预发布。更新地址和渠道修改后需重新检查。检查后由管理员确认安装。

更新主机填 `github.com` 或留空时使用 GitHub Releases。正式渠道查询最新正式版，开发渠道从最近 100 个发布中选取最高规范版本，响应上限 8 MiB。GitHub 支持指定同渠道标签。后台任务独立于投屏服务，浏览器关闭、服务停止或 rpcd 重载后可恢复读取状态。

首次引导验证脚本哈希、公钥指纹、签名清单和辅助程序后建立信任。修改更新地址只更换下载位置。设备仍以原发布仓库和公钥验签，以系统 CA 验证 HTTPS。GitHub 下载保留原域名限制。

## Cloudflare 与自建更新源

1. 将 `--mirror-latest latest.json` 加到 `scripts/prepare-github-release.py` 的签名命令。可在原签名环境中生成版本附件和目录 JSON。`cowplay-latest.sig` 随版本附件发布，并列入 `SHA256SUMS`。版本目录的签名覆盖渠道、版本和发布清单 SHA-256。
2. Cloudflare Pages、Workers 静态资源和 Caddy 使用同一组路径。先发布 `/cowplay/releases/<标签>/` 下的签名附件，再原样将 `latest.json` 更新到 `/cowplay/api/latest.json`。目录和附件均从同一个 HTTPS 主机直接提供。
3. 在 LuCI 的“更新主机”只填写主机名或主机加端口，例如 `cowplay-mirror.example.com`、`cowplay-mirror.pages.dev` 或 `192.0.2.10:10443`。保存后选择镜像发布的渠道。更新器自动补齐 HTTPS 和版本目录路径。已有的完整目录地址继续可用，页面只显示主机。

已经装有旧版更新器的设备需要先用签名 APK 或 GitHub Releases 安装带更新主机设置的版本。GitHub 的签名引导命令按其指定的标签下载，保留设备已保存的更新地址。

### 直接使用 Cloudflare R2

R2 直接通过公共自定义域名提供 HTTPS 下载，无需 Worker。使用专用发布桶，正式版和开发版各用自己的桶与域名。R2 的版本目录由对象键的前缀形成，上传时自动写入 `cowplay/releases/<标签>/`。F50 的“更新主机”只填域名，例如 `updates.example.com`。 [Cloudflare 公共桶说明](https://developers.cloudflare.com/r2/buckets/public-buckets/)

#### 本地构建并发布

构建使用仓库现有的 Node、Docker ARM64 和 Alpine 工具链。发布工具使用官方 Cloudflare CLI `cf`、Python 3.11+、curl 8.4+ 和 OpenSSL。准备已启用 R2 的 Cloudflare 账户及专用更新域名。在该账户创建一个 Account API Token，授予账户的 `Workers R2 Storage Write` 和域名所属 Zone 的 `Zone Read`，并通过安全环境注入 `CLOUDFLARE_API_TOKEN`。本地签名仍使用现有的 `RELEASE_SIGNING_KEY` 和 `EXPECTED_PUBLIC_KEY_SHA256`。 [Cloudflare 账户令牌](https://developers.cloudflare.com/fundamentals/api/get-started/account-owned-tokens/) · [R2 权限](https://developers.cloudflare.com/r2/api/tokens/)

```sh
export R2_HOST=updates.example.com
make r2-release
```

入口构建网页和 OpenWrt 双 APK，并签名双包、APK 索引和更新目录。`cf` 从更新域名查找 Cloudflare 账户和 Zone，开发版用 `cowplay-dev`，正式版用 `cowplay-stable`，并自动创建缺失的桶。为专用空桶绑定域名后，等待域名和 TLS 生效。只准备桶和域名时可单独运行 `make r2-provision`。上传时 `cf` 用原令牌签发桶内 `cowplay/` 前缀的短期 S3 凭据，程序通过 R2 S3 API 条件写入。 [R2 短期凭据](https://developers.cloudflare.com/r2/api/s3/temporary-credentials/) · [R2 条件写](https://developers.cloudflare.com/r2/api/s3/conditional-operations/)

产物保存在输出显示的 `target/r2-release/v<版本>.<随机后缀>/`。标签一旦写入只能复用逐字节相同的附件。上传中断或证书尚未生效时，用原目录重试。

```sh
make r2-upload R2_RELEASE_DIR=target/r2-release/v0.0.2-r43.XXXXXX
```

R2 与 Caddy 发布同一标签时复用其中的 `assets/` 和 `latest.json`。工具通过 R2 S3 API 读取并验签已有目录，条件上传并逐件从 S3 读回核对版本附件，再以条件写切换 `/cowplay/api/latest.json` 并从 S3 读回确认。公网下载可按下文单独验签。桶已有不同渠道或更高版本时会停止。版本附件允许缓存，`latest.json` 使用 `no-store`。若域名配置了覆盖对象标头的缓存规则，让 `/cowplay/api/latest.json` 绕过缓存。 [R2 一致性与条件写](https://developers.cloudflare.com/r2/reference/consistency/)

#### 标签构建时同步 R2

R2 同步只需要两个 GitHub 配置项。

- 仓库 Variable `COWPLAY_R2_HOST` 填写对应渠道的更新域名。
- `release` Environment Secret `COWPLAY_R2_API_TOKEN` 填写上述 Cloudflare Account API Token。

填写域名即启用同步，签名前检查是否已设置令牌。标签工作流构建、签名一次，先发布并校验 GitHub Release，再用同一份附件发布到 R2。GitHub 附件含 `cowplay-latest.sig`，R2 同时发布供镜像更新器使用的 `latest.json`。若 GitHub 已成功而 R2 失败，可在产物保留期内重跑失败任务，`publish-r2` 会取用同一份签名产物。

同一个标签只选择一处构建和签名。仅发布 F50 双包可用本地 `make r2-release`，同时发布 GitHub 与 R2 时使用标签工作流。Caddy 也可从该工作流下载并复用 `cowplay-signed-r2` 产物。

#### 验签下载

下载不需要凭据。省略 `--tag` 时读取最新签名版本。文件写入 `--output` 下独立的标签目录。已有自选名称的桶或 R2 开发域名可继续使用，发布时通过 `scripts/cowplay-r2.py publish --help` 查看如何指定桶和 S3 端点。已有命令仍可带 `--host`，工具会检查主机名格式。

```sh
python3 scripts/cowplay-r2.py download \
  --host updates.example.com --tag v0.0.2-r43 --output target/r2-downloads
```

## 更新事务

安装先验证签名、大小、SHA-256、包名、双包版本、架构、OpenWrt 版本、空间和依赖，再停止原服务，在设备本地备份私有状态、UCI 与 APK world，执行双包安装并恢复原运行／自启选择。失败保留任务与备份，不自动回滚状态或盲目降级。备份不上传 GitHub。

本版不自动启用 `cowplay-restore` 服务，也不承诺固件升级后自动重装。固件升级、刷机和内核变更需独立验证；F50 厂商 5.4 内核不能安装官方 6.12 内核模块。

## Actions 与发布渠道

1. main、PR 或手动触发会在 x86_64、ARM64 原生 runner 构建静态程序、网页和安装材料，运行 Rust、浏览器与安装相关检查。
2. ARM64 构建 OpenWrt 双包并进行隔离安装与生命周期验证。
3. 汇总实际产物，用一次性测试密钥验证完整发布清单。测试私钥和测试签名附件不上传。
4. 与包版本匹配、位于 main 历史的标签才进入 Release 任务。`packaging/release-policy.json` 的 `channel` 必须明确为 `dev` 或 `stable`。当前为 `dev`，发布成 Pre-release 且不标记 Latest；正式版本须在验收和维护者确认后显式选择 `stable`。缺失或未知渠道使构建失败。发布任务验证生产公钥与仓库公钥完全一致，签名双 APK、发布清单和 SHA256SUMS。
5. 正文、首次安装命令与 GitHub 预发布标记使用同一渠道策略，不自动汇入提交、PR 或现场记录。本地完成签名与哈希验证，草稿上传后下载全部附件，以 `diff --recursive` 与本地已验证目录逐字节比较，同时拒绝缺失、多余或变更的文件；通过后才发布，并显式设置渠道与 Latest。已发布附件不可覆盖；修复使用新版本号。现有版本分类纠正使用原位元数据修改，保留签名附件。

生产密钥配置为 GitHub Secret `COWPLAY_RELEASE_SIGNING_KEY`，公开 PEM 的 SHA-256 配置为 Variable `COWPLAY_RELEASE_PUBLIC_KEY_SHA256`。`release` Environment 的审批规则由仓库管理员按需设置；工作流引用 Environment 不等于已设审批规则。签名私钥只临时写入 runner 私有目录，退出删除，签名容器禁网络。设备只接收公钥。

工作流使用 [GitHub 官方 Action 并固定完整提交 SHA](https://docs.github.com/en/actions/reference/security/secure-use#using-third-party-actions)，原生 `docker://` Action 运行固定摘要的 Rust 镜像，官方 Action 管理 Node、Cargo 依赖缓存与产物传递。组合命令集中在 Makefile：`check-release`、`ci-web`、`ci-browser`、`ci-build`、`release-test`、`release-sign` 和 `release-publish`，本地容器入口也复用原生打包目标。发布使用 runner 自带的官方 `gh`，签名与兼容清单复用 APK v3／OpenSSL。增加外部发布 Action 会使其代码及依赖获得发布任务权限，固定版本仍需审查源码；当前未引入此类依赖。镜像摘要不固定 runner、npm 审计数据或 Alpine 在线安装的软件包，不能据此宣称完全可复现。

常规 GitHub Release 包含以下 13 个安装与验证文件。启用 R2 同步时另有更新目录的签名 `cowplay-latest.sig`。

| 内容 | 数量 | 必要性 |
| --- | --- | --- |
| OpenWrt 核心与 LuCI APK | 2 | F50 安装与管理 |
| `packages.adb` | 1 | 签名 APK 索引，通过 GitHub Release 按包名安装 |
| Linux x86_64、ARM64 归档 | 2 | 对应平台安装，含许可证与归属 |
| `release-key.pem` | 1 | 验证发布签名，使用前独立核对指纹 |
| `cowplay-release.json`、`cowplay-release.sig` | 2 | OpenWrt 更新的签名兼容清单 |
| `SHA256SUMS`、`SHA256SUMS.sig` | 2 | 所有附件的完整性与真实性 |
| Linux、OpenWrt 下载脚本 | 2 | 经过校验的安装入口 |
| `cowplay-updater-aarch64` | 1 | 首次 OpenWrt 安装的验签与事务辅助程序 |

LuCI 复制命令放在 Release 正文，不再另发文本附件。发布正文使用 `--notes` 输出到附件目录之外，工作流仅上传附件目录。回归验证精确文件集合、完整校验覆盖和测试私钥不进入输出。GitHub 自动提供的源码归档不属于自定义附件。

附件没有设备身份、私钥、配对、配置备份、现场日志或截图。公开源码仅包含运行、构建、回归、使用与必要供应链材料；README 图片不得包含私人资料。开发现场记录和本地交接过程不进入公开仓库。保留维护者指定作者邮箱，其他身份与私有内容分别审查；删除当前文件不会清除 Git 历史。

当前验证状态以 [Actions](https://github.com/helloworlde/cowplay/actions) 为准。隔离测试不代表真实 iPhone、车辆、音频、热点、长期运行或固件升级验收。原生 CarPlay 图标慢／缺失尚缺现场资源记录，不能把网页图标缓存修复视为该问题已解决。
