# Tesla BLE 配对、连接与数据恢复修复

基线：CowPlay `aa14bd3`；对照 tesla-ble `d060540` / swift-tesla-ble `9a10b7c`。本记录只使用合成车辆数据。实现、本地验证、真实车辆验收分别记录，不以模拟结果代替现场验收。

## 逻辑对比

tesla-ble 是 Swift 应用，协议和 BLE 实现由 swift-tesla-ble 提供；CowPlay 是通过私有 BlueZ/D-Bus 运行的 Rust 服务。以下比较的是状态和恢复行为，不要求搬用平台 API。

| 环节 | tesla-ble / swift-tesla-ble | CowPlay 基线与本轮处理 |
| --- | --- | --- |
| 首次配对 | pairing 模式只建 BLE 连接，发送 addKey，车辆物理确认后回到普通认证连接；任务可取消并等待退出 | 保留物理确认和身份；修正绝对 90 秒窗口被次数上限提前截断，成功后自动监测（T08/T09） |
| 身份和认证 | 普通连接分别协商 VCSEC、Infotainment 会话；Dispatcher 关联请求与路由 | 保留只读 Monitor 和独立 Driver；按身份、域保存 Client，WAIT 继续等待；迟到 UUID/route、跨域回复不能改变当前请求（T01/T05） |
| 重复连接 | TeslaVehicleClient.connect 在非 disconnected 状态直接返回 | 修正重复点击重启任务；同时保留配置变化和失败后的显式重试（T10） |
| 被动恢复 | ConnectionBackoff 持续退避，最高 15 分钟；ConnectionGeneration 隔离旧连接完成 | 修正三次失败即结束；单次连接、扫描和退出有期限，循环可取消，清理不确定时停止再连（T04/T11） |
| 数据读取 | VehicleManager 的 Hot/Warm/Cold 和焦点读取共用链路，各类别单独刷新；休眠采用较慢节奏 | 保留现有电量/续航/胎压类别；分类超时和临时错误独立退避、自动恢复；新增只读休眠探测，不自动唤醒（T02/T03/T07） |
| 空调交接 | 命令和轮询经同一车辆 client/dispatcher；应用暂停轮询时保留 BLE 链路 | 修正每次空调操作断开监测、清空无关数值；排空一个已开始的有界读取再交接，不开启后续读取（T05） |
| 命令结果 | 命令反馈和后续状态刷新是不同事件 | 修正 ACK 后不读回；保留 confirmed，单独报告 readback_failed，不以 ACK 伪造车辆状态、不重发控制（T06） |
| 错误与数据可信度 | 协议错误和带时间的数据模型分别处理 | 修正错误 7 的配对误导及未知采样时间标为新鲜；接收时间不能替代车辆采样时间（T12/T13） |

对照源码入口：tesla-ble 的 `TeslaBLEApp/Services/VehicleManager+Pairing.swift`、`VehicleManager+Polling.swift`、`VehiclePollingPlan.swift`、`ConnectionBackoff.swift`；swift-tesla-ble 的 `Sources/TeslaBLE/Client/TeslaVehicleClient.swift`、`Dispatcher/Dispatcher.swift`、`Session/VehicleSession.swift`。CowPlay 对应实现为 [worker](../src/tesla_ble/worker.rs)、[会话所有者](../src/tesla_ble/session.rs)、[管理状态](../src/tesla_ble/management.rs)、[控制和回读](../src/tesla_ble/climate.rs)、[协议](../crates/core/src/tesla/session.rs)。

## 修复清单与验收条件

| ID | 问题 | 验收条件 | 进度 | 验证 |
| --- | --- | --- | --- | --- |
| T01 | 握手 WAIT 被误判失败 | 匹配的 WAIT 保持等待，不安装会话、不消耗重连 | 已修复，本地通过 | 基线最小报文初败已保留；新增回归通过 |
| T02 | 临时错误三次永久暂停类别 | 每类独立退避并自动探测，成功恢复该类，其他类别不受阻 | 已修复，本地通过 | 分类退避到期自动恢复、其他类别独立更新回归通过 |
| T03 | 本地读取超时阻断其他类别 | 完整发送后的读超时退役 UUID，继续其他类别；不复用半帧链路 | 已修复，本地通过 | 完整读超时继续下一类、半帧拒绝复用回归通过 |
| T04 | 三次失败后停止恢复 | 被动失败持续有界退避，每次尝试有限且可取消；主动断开停止 | 已修复，本地通过 | 第四次被动失败仍重试、停止可取消；跨运行时重建保留主动断开回归通过 |
| T05 | 空调操作拆建监测连接并清数据 | 同车辆共享一个自有 GATT 链路，身份会话隔离，保留其他类别数据；异常链路仍清理 | 已修复，本地通过 | 生产合成在途交接、启动瞬间数据保留、连接计数不变；半帧/abort清理通过 |
| T06 | 控制 ACK 后没有读回 | 命令至多发送一次；ACK 与读回结果分开，读回真实状态，不推测温度 | 已修复，本地通过 | 生产加密控制只发一次，ACK后实读状态；ACK后取消/读回失败独立回归通过 |
| T07 | 无休眠识别与读取节奏 | 只读 VCSEC 状态识别休眠，休眠降低探测频率，醒来恢复；不自动唤醒 | 已修复，本地通过 | VCSEC加密回复、无UUID/旧route/跨域拒绝回归通过；真实固件待验 |
| T08 | 90 秒窗口提前耗尽 | 窗口使用同一绝对期限，快速拒绝不会提前结束，取消与清理有界 | 已修复，本地通过 | 十四次快速拒绝后成功、绝对到期/预取消/半帧无重试通过 |
| T09 | 配对成功未启动读取 | 成功后自动进入读取，失败/取消不自动重新配对 | 已修复，本地通过 | 生产 Manager 接收合成对端批准公钥后自动监测通过 |
| T10 | 重复连接重启任务 | 正在连接/已连接时复用当前任务；显式失败重试仍有效 | 已修复，本地通过 | 重复Connect单任务，失败显式重试和配置变更重载通过 |
| T11 | 手机扫描阻挡车辆并耗尽重试 | 发现占用时可取消等待，不抢占其他扫描，释放后自动继续 | 已修复，本地通过 | 真实D-Bus扫描释放/等待取消通过，不停止其他扫描 |
| T12 | 权限不足误报未配对 | 未知/禁用密钥归未授权类，错误7独立提示权限/车辆条件限制，不猜测具体原因或误导重新配对 | 已修复，本地通过 | 核心错误码与网页/LuCI权限提示回归通过 |
| T13 | 缺采样时间仍标为可信新鲜电量 | 接收时间与车辆采样时间严格区分，未知采样时间不标为当前采样值 | 已修复，本地通过 | 缺时间报文初败修复，核心新鲜度与网页隐藏断言通过 |

## 范围差异

- Vehicle Monitor / Driver 分离是最小权限设计，保留两个身份及已有密钥，不升级 Owner、不迁移或删除用户身份。
- 本轮不增加行驶、位置、媒体等产品数据类别；VCSEC 仅增加解决 T07 必要的只读休眠状态。
- 已知外设快速连接与带时间的历史胎压展示属于先前列明的架构/产品差异，不作为已承诺功能混入此次修复；过期值不冒充实时值。
- 不新增依赖、配置或开关，协议号保持不变。修复通过组合验证和独立评审后提交、合入本地 main、构建开发包并安装 F50，保留现场配置、身份与配对；不发布。

## 验证记录

- 初始评估：Tesla 相关 57 项通过，1 项隔离浏览器贯通用例跳过；首轮 4 项受沙箱本机 socket 限制，换允许临时 socket 的隔离验证环境后通过。该结果属于基线。
- 修复期间每项记录触发测试、初败、修复与复验；最终运行组合版本的 workspace、前端构建及相关浏览器回归。
- 真实车辆授权、休眠/唤醒恢复、实际读数变化、手机扫描共存与长期连接仍需现场验收。

## 参考

- [Tesla 官方协议](https://github.com/teslamotors/vehicle-command/blob/0a582da430c4aca6d397fb6cbed5b4d6bb380125/pkg/protocol/protocol.md)
- [Tesla 官方错误码](https://github.com/teslamotors/vehicle-command/blob/0a582da430c4aca6d397fb6cbed5b4d6bb380125/pkg/protocol/protobuf/universal_message.proto)
- [BlueZ Adapter API](https://github.com/bluez/bluez/blob/master/doc/org.bluez.Adapter.rst)

## 实现与阶段复验

- T01/T12/T13：新增核心回归先失败后通过；覆盖 WAIT 保留待处理握手、权限码 7 不当作缺失密钥、未知采样时间不作为新鲜当前值。
- T02/T03/T04：分类恢复测试覆盖退避前不探测、到期无需重连自动恢复、单类本地超时不阻挡另一类；真实临时 socket 的连续四次失败回归通过，验证三次后仍运行且可取消。
- T05/T06：单自有 GATT 连接跨任务交接并保留分类退避；双向半帧不复用；服务 actor abort 后由显式清理所有者断开；ACK 后取消仍 confirmed。ACK 与读回的授权失效、传输故障分别处理，不重发控制。
- T07：新增仅支持休眠状态查询的 VCSEC 客户端，域/身份隔离，每请求新 route，允许数据回复缺 UUID，握手仍严格校验 UUID；旧 route、跨域与控制请求拒绝回归通过。真实固件行为未验收。
- T08/T09/T10/T11：按绝对期限等待授权，十二次快速拒绝后仍可成功；成功配对启动读取；健康连接请求幂等、失败退避可显式重试，外部 VIN/密钥配置变化仍重载；扫描占用等待与取消回归待最终复验。
- 阶段结果：Tesla 运行时 52 通过、1 ignored，核心 21 通过；这不是最终组合版本结果。
- 页面初败：新增 ACK/读回断言发现 LuCI 仍显示普通 confirmed 文案（共享网页已正确），修正 LuCI 相同状态分支，保留初败日志后复验。
- Browser 插件未提供，复用仓库既有隔离 Chrome/CDP 和官方 LuCI 夹具；不安装新的浏览器依赖。
- 独立工作树最终阶段：workspace 474 项通过、2 项既有环境测试 ignored；未修改依赖或锁文件。合入最新 main 后仍需组合复验，不能沿用此数量作为交付结果。
- 生产合成对端 `python3 scripts/test-tesla-session.py` 通过：实际 Manager/worker/GATT/加密链路，分别物理批准合成 Monitor/Driver 公钥，覆盖配对后自动监测、在途读取交接、单次命令、ACK、读回、继续监测及最终显式断开。
- 初败保留：合成 D-Bus 路由夹具修正前的错误、重复清理误报、在途读取交接导致瞬时清空数据均有初败记录。后两项通过实际连接回归修复，未放宽用户可观察断言。
- 补充边界修复：完整回复后的半帧尾部禁止 Resync 继续发送；停止后不再发起休眠查询或读取重试；worker 与显式 GATT 清理共用原服务退出截止时间，超时标为清理未确认。

## 最终组合复验

- 组合 `34a9d62` 的 main 连接恢复、界面和媒体修复；开发版本 `0.0.2-r14`，前后端 BUILD_ID 为 `cowplay-0.0.2-r14-tesla-reliability-20261113`，PROTOCOL 10。
- `cargo test --workspace --locked`：498 项通过、0 失败、2 项既有环境测试 ignored（外网 ACME staging 和隔离 Linux/NSS 浏览器贯通）。`cargo check --workspace --locked --no-default-features` 通过。
- `python3 scripts/test-tesla-session.py`：生产 Manager、D-Bus/GATT 和车辆加密合成总链通过。入口复用 workspace 已锁定依赖，不新增 Cargo 包。
- 前端构建、官方 LuCI/管理网页（1280×720、800×480、390×844）、配对、投屏浏览器回归通过；Tesla 用例没有浏览器错误/警告。投屏日志中的 synthetic decoder failure 是既有故障注入，并已验证恢复。
- 包生命周期和部署自启保留测试通过；AArch64 包及现场安装结果在下一节记录。
- 组合版本另修复两项问题：自动重建丢失 Tesla 主动断开意图、自动重建丢失清理失败阻断。恢复意图在新 worker 启动前继承，两种情形均覆盖启动及 Feed 重试零连接；清理失败连显式 Connect 也不能绕过。相关边界已通过回归。
- 保留初败：独立合成入口只构建 cowplay 时，main 新增的 paused-time 测试缺少 workspace 的 test-util 特性；入口改为标准 workspace 构建后通过，未改依赖。容器官方包源等待后改用镜像既有编译器和缓存离线构建，不放宽签名或网络认证。

## 包验证与安装

- 锁定 AArch64 musl 镜像离线构建成功，静态 ELF 验证及私有 BlueZ/D-Bus 运行时闭包校验通过。
- 双 APK 使用本次开发安装独立临时密钥逐包签名并严格验证；不替换正式更新公钥。签名工具批量处理失败的输出包和日志已保留，最终校验均为 OK。
- APK v3 发布附件/签名/篡改拒绝隔离测试通过，未发布任何附件。
- 新隔离 OpenWrt 根中的 r13→r14 升级、卸载重装、LuCI post-install、状态/权限/策略保留、静态程序和私有运行时验证通过。合成 Tesla Monitor/Driver 身份、手机配对、证书、访问配置的内容哈希及权限保留也通过。
- F50 安装与安装后核验：待执行，不计为通过。
