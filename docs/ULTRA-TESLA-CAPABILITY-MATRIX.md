# Ultra 与 Tesla BLE 能力对照及实施清单

当前温控行为以 [安装说明](INSTALL-OPENWRT.md#tesla-管理入口) 为准。存有 Driver 身份且车辆与当前 iPhone 已连接时，Ultra 可直接操作空调。下文带版本的记录描述对应版本。

核对日期：2026-11-14。CowPlay 基线：`main` / `52b16dc`。本清单先于功能修改建立，用作后续实施和验收的固定索引；**清单列出能力不代表已经实现或通过实车验收**。

第 2–3 节保留基线对照，第 4、8 节记录本次实施进度；后续增量不覆盖或删掉尚未实现的条目。

## 1. 来源、术语与结论边界

| 来源 | 固定版本 | 本次核对内容 |
| --- | --- | --- |
| [tesla-ble](https://github.com/helloworlde/tesla-ble/tree/d0605400f934ac99d5a9c3edf2269e861da8802a) | `d0605400f934ac99d5a9c3edf2269e861da8802a` | `TeslaBLEApp/Models/VehicleSnapshot*.swift`、`Services/VehiclePollingPlan.swift`；区分 BLE、TeslaMate、推导值 |
| [swift-tesla-ble](https://github.com/helloworlde/swift-tesla-ble/tree/9a10b7c9633f211fbcbafe86ce6c5977ea000a53) | `9a10b7c9633f211fbcbafe86ce6c5977ea000a53` | `Sources/TeslaBLE/Commands/{StateQuery,VehicleQuery,Command}.swift`、`Model/` 及 Mapper；这是 tesla-ble 当前锁定的协议库 |
| [Tesla 官方 VehicleData 定义](https://github.com/teslamotors/vehicle-command/blob/0a582da430c4aca6d397fb6cbed5b4d6bb380125/pkg/protocol/protobuf/vehicle.proto) | `0a582da430c4aca6d397fb6cbed5b4d6bb380125` | CowPlay [现有锁定来源](../research/tesla-ble-lock.json)；[查询／控制定义](https://github.com/teslamotors/vehicle-command/blob/0a582da430c4aca6d397fb6cbed5b4d6bb380125/pkg/protocol/protobuf/car_server.proto) |
| [LIVI VehicleState](https://github.com/f-io/LIVI/blob/8440e4b1d1bc3850d0c35a0a4f77df0dfac3dd32/native/crates/livi-cp/src/vehicle_state.rs) | `8440e4b1d1bc3850d0c35a0a4f77df0dfac3dd32` | CowPlay [现有 Ultra 来源](../research/ultra-livi-lock.json)，含 body / climate / engines / media / navigation / resources / settings / volume |
| [LIVI telemetry 数据去向](https://github.com/f-io/LIVI/blob/8440e4b1d1bc3850d0c35a0a4f77df0dfac3dd32/native/crates/livi-core-proto/src/telemetry.rs) | 同上 | 逐项区分 LIVI 本机 UI、Android Auto、Classic CarPlay 和 Ultra；再用 [cp_telemetry.rs](https://github.com/f-io/LIVI/blob/8440e4b1d1bc3850d0c35a0a4f77df0dfac3dd32/native/crates/livi-core/src/cp_telemetry.rs) 核实实际传输路径 |

这里的“Ultra 支持”指有上述可核查实现或字段定义，**不是 Apple 完整 Ultra 规范清单**。没有找到映射的能力记为“未证实”，不能据此断言 Ultra 整体不支持。

路径标记：

- **VSP**：Ultra `vehicleStateProtocol` 原生服务／特征，可向 iPhone 发布、读取、订阅；是否显示仍取决于手机、主题和会话。
- **CSM**：iAP2 `VehicleStatusUpdate`，Classic 与 Ultra 共用，不是新增 VSP 特征。
- **会话**：CarPlay 会话控制或 NMEA 等既有通道，不等于 Ultra 原生仪表字段。
- **本机**：CowPlay 自己的网页；此处展示数据不能算作 Ultra 原生接入。
- **条件**：有相近字段，但枚举、单位、数据来源、读写语义或权限还需要核实。
- **未证实**：本次固定版本内没有找到等价原生字段，保留条目，后续不靠猜测 IID 或类型接入。

“BLE 可读”指当前 Swift 协议库有查询与解码路径；不保证每个车型、配置、车辆权限或固件都会返回。Swift 库的 Tesla 上游 pin 为 `49977a18fd68567501d59e16a6c9e4a8b9348544`，与 CowPlay pin 不同；不能把其全部模型直接视为 CowPlay 已支持。实施前须再次核对所需字段在 CowPlay 锁定协议中的位置。

## 2. Ultra 侧能力总览

| ID | 可核查能力 | 实际路径及边界 | CowPlay 基线 |
| --- | --- | --- | --- |
| U01 | 电量百分比、剩余续航 | VSP fuel / trip computer；CSM 电量／电动续航 | 已接入真实 Feed；未知／过期值不冒充零 |
| U02 | 总里程 | VSP `odometerKm` / `odometerMiles` | 上游定义已复用，live profile 主动裁掉了 odometer 服务 |
| U03 | 电机功率 | VSP electric engine `power`，支持负功率 | 有定义与 `with_engines`，live profile 未启用；`set_gauges` 还没有功率赋值入口 |
| U04 | 四轮胎压、压力状态、传感器状态 | VSP tires，各轮独立 | 已接入压力；只标传感器 active / waiting，尚未接车辆警告 |
| U05 | HVAC 总开关、双区目标温度 | VSP climate，手机可请求写入 | Driver 身份、当前已认证的 CarPlay 与车辆连接、单次命令和真实读回 |
| U06 | 双区当前舱温 | VSP `driverCurrentTemperature` / `passengerCurrentTemperature` | 原定义有，live profile 裁掉了两个当前温度特征；Tesla 只有一个舱温，不得冒称独立双区测量 |
| U07 | 自动空调、压缩机、MAX AC、最大除霜、内循环、双区同步 | VSP climate 相应布尔特征 | 模板有；真实 profile 未开放。是否有 Tesla 等价读数／命令见 C 表 |
| U08 | 风量、自动风量、送风方向 | VSP fan / vent，含 AUTO | 模板有；真实 profile 未开放。Tesla 原始档位／方向不直接等价 |
| U09 | 前／后窗加热、前排座椅加热 | VSP window heating / seats | 模板有；真实 profile 未开放。座椅强度档位不同，见 C12 |
| U10 | 车外温度、是否充电、当前充电接口 | CSM 参数 4 / 25 / 28 | CowPlay 当前 CSM 只发电量及续航，待接入其他参数 |
| U11 | 电池最小／当前／最大 Wh、满电最大续航 | CSM 参数 21 / 22 / 23 / 30 | 定义可核查，Tesla BLE 不直接提供可信容量，不能用充入电量替代 |
| U12 | 行驶限制、驻车视频条件、昼夜模式 | 会话 LimitedUi / VideoAllowed / NightMode 等 | 上游根据挡位决定限制／驻车；不是原生 P/R/N/D 仪表显示 |
| U13 | GPS 位置、航向、速度等 | NMEA / iAP2 位置通道；独立于 VSP | 尚未接入 Tesla 数据；缺失坐标系／采样时间／有效性时不得注入 |
| U14 | 地图／转向卡片／指南针／ETA／限速内容区 | Ultra cluster content；导航也有手机拥有的特征 | 上游有。不能把 Tesla 导航文本直接写入手机拥有的导航字段 |
| U15 | 车速原生转发 | 上游 telemetry 明确为 TODO；本机仪表可显示 | 不能声称已找到 Ultra 原生 speed 特征，先保留在本机需求 |
| U16 | 音量、Radio / Media / Now Playing | VSP audio / media / volume | r28 保留原生不可用结构；尚无真实电台／调谐或独立音量后端，Tesla 媒体与 iPhone CarPlay 媒体是不同来源 |
| U17 | 车型布局、内外饰资源、图片包、厂商信息 | VSP resources / automaker settings | 有通用布局与状态信息；不是读取到真实 Tesla 外观配置 |
| U18 | 通知、通知历史、临时内容 | VSP notifications / history / cluster | 历史服务存在；警告来源、去重／撤回和内容区需单独接入 |
| U19 | 燃油转速、油耗／平均油耗 | VSP combustion engine / fuel efficiency | 模板有；Tesla BLE 没有对应发动机 RPM 或可信 L/100km 读数，不用于 EV 能耗 |
| U20 | 安全带、气囊、ABS、转向灯等完整告警仪表 | LIVI 有本机 telltales；不能由此推定已进入 Ultra | 当前证据没有建立与 Tesla BLE 的原生端到端映射 |

## 3. Tesla BLE 数据与 Ultra 逐项对照

### 3.1 电池、续航及充电

| ID | Tesla BLE 可读数据 | Ultra 可用位置 | 基线情况／实施决定 |
| --- | --- | --- | --- |
| E01 | `batteryLevel` / `usableBatteryLevel` | VSP 电量，CSM 参数 24 | 已接 batteryLevel；usable 是另一语义，不能悄悄覆盖显示 SOC |
| E02 | rated / estimated / ideal 三种续航 | VSP range；CSM 电动续航 | 已接 rated。三种分别保留来源，不拼接为同一读数；mile → km |
| E03 | `chargingStatus` | CSM `is_charging` | r25 已接 CSM 参数 25；仅 Charging=true，其他已知阶段=false，未知不发布 |
| E04 | `connectedCableType`、快充类型／品牌／是否存在 | CSM `active_connector`，条件映射 | r25 条件接参数 28：仅已确认的 J1772、Type2、CHAdeMO、GB/T AC/DC；CCS / NACS 未确认则保留未知 |
| E05 | 实际充电功率、电压、实际／导引电流、请求／最大电流、相数、chargingAmps | 未证实对应原生充电仪表；可本机显示 | 保留字段，不能塞进电机驱动功率 U03 |
| E06 | 充电速率、预计充满／达到限额时间 | 未证实；本机或明确标注的信息行 | 保留；mi/h 不是车速，接收时刻不是预计时间的原始采样时刻 |
| E07 | 本次充入 kWh、rated / ideal 增加里程 | 未证实 | 不等于电池剩余 kWh 或整包容量，不能用于 U11 |
| E08 | 限额、推荐／最小／最大限额、一次性限额及原因、maxRangeChargeCounter | 无已核实的专用原生控件；可只读信息行 | 保留；读取限额不授权修改充电设置 |
| E09 | 充电口开关／锁扣／颜色／低温模式／线缆解锁 | 未证实专用原生车身控件 | 保留；开着充电口不等于插枪，更不等于充电 |
| E10 | 计划充电／出发、本地分钟、启用／pending、非高峰、预热 | 未证实原生计划 UI | 保留；需时区／重复日期／一次性等语义，不凭时间戳重建计划 |
| E11 | userChargeEnableRequest / chargeEnableRequest、managed charging 状态／时间／取消原因、太阳能充电 | 未证实 | 保留原始状态；不能从 request 标志推断实际充电 |
| E12 | Outlet / power-feed 状态、SOC 限额、剩余时间、Powershare 功率／状态／原因 | 未证实专用原生 UI | 特定车型能力，保留，不映射到驱动功率或主电池容量 |
| E13 | 家／工作地坐标 | 没有必要的 Ultra 车辆状态映射 | 私有位置数据，不进入通用状态日志、公开截图或通知 |
| E14 | tripCharging / superchargerSessionTripPlanner | 未证实 | 保留；不等于本机正在导航或实际充电 |
| E15 | 可信电池容量／当前剩余 kWh、可信满电最大续航 | Ultra CSM 支持，当前 BLE 模型无直接同义字段 | 阻塞：不以充入电量、SOC 或当前 rated range 简单外推后冒称车辆读数 |

### 3.2 行驶、里程、位置与导航

| ID | Tesla BLE 可读数据 | Ultra 可用位置 | CowPlay 当前情况／实施决定 |
| --- | --- | --- | --- |
| D01 | `speed_float` / legacy 整数车速 | Ultra 原生转发未证实；本机可显示 | 待接入；优先有效浮点，否则整数，mph → km/h；缺失不当作静止 |
| D02 | `shift_state` P/R/N/D | 会话行驶限制／驻车条件；本机挡位 | 待接入；不能把未上报／Invalid／SNA 当 P，或声称已能在 Ultra 显示挡位 |
| D03 | `power`，负值为回收 | VSP electric engine power | 可补；保留符号和 kW，不能误按 unsigned 解码 |
| D04 | 总里程 `odometer_in_hundredths_of_a_mile` | VSP odometer | 可补；百分之一英里 → km，与 trip 里程不同 |
| D05 | 目的地、剩余分钟／英里、拥堵延迟、到达能量估计 | 有 cluster 内容区；无已核实等价的车 → 手机原生导航字段 | 保留。需核实到达能量单位，不沿用 Swift 注释直接断言 kWh 或百分比 |
| D06 | 目的地坐标、lastRouteUpdate / lastTrafficUpdate | 未建立对原生导航的直接注入路径 | 保留；Tesla 车载路线与 iPhone 路线不得混写 |
| D07 | WGS84 / corrected / native / geo 多组坐标、heading / geoHeading | NMEA 位置通道，条件支持 | 后续独立增量；明确坐标系、有效性、时间和来源后再注入；不混用中国偏移坐标 |
| D08 | GPS as-of、坐标类型、GPS valid、误差、elevation、原始／估计距离 | 位置有效性和 NMEA 部分字段 | 保留；精度、海拔缺失时不能伪造 GPS fix／卫星质量 |
| D09 | locationName / homelinkNearby | 无已核实原生等价字段 | 只作私有信息，不据此生成街道地址或地点轨迹 |
| D10 | 车辆 DriveState 采样时间／路线刷新时间 | 所有显示／下发的新鲜度依据 | 必须保留；收到 BLE 包不代表各字段刚被车辆采样 |
| D11 | 行程距离／平均速度／能耗／轨迹历史 | 此 BLE 库没有对应历史查询；tesla-ble 的历史来自 TeslaMate | 不把 TeslaMate、录制推导值或 Fleet API 能力计入 BLE 直读；本轮不引入这些数据源 |

### 3.3 温度、空调和座椅

| ID | Tesla BLE 可读数据／控制 | Ultra 可用位置 | CowPlay 当前情况／实施决定 |
| --- | --- | --- | --- |
| C01 | HVAC 是否开启；on / off 命令 | VSP `hvacOn` | 已有受限控制；状态必须读回，ACK 不当作开启状态 |
| C02 | 驾驶位／副驾目标温度；setTemperature | VSP target temperature 520 / 534 | 支持单区或双区控制。命令仅携带所填温区，实际温控及同步行为以车辆为准 |
| C03 | 车辆允许的最低／最高温度 | VSP 目标温度 metadata | 已读；手机是否会动态重建范围需验收。LO / HI 端点语义不能仅按数字断定 |
| C04 | 单一舱内温度 `insideTempCelsius` | VSP 双区 current temperature 521 / 535 | 待接入；只有共用舱温，须明确标注共用来源，不伪造两只独立传感器 |
| C05 | 车外温度 `outsideTempCelsius` | CSM outside_temperature，参数 4 | 可补；不是双区舱温，也不能直接塞成目标温度 |
| C06 | 风量 `fanStatus` | VSP fanLevel / fanOn | r25 只读 fanLevel / fanOn；仅接受原始 0–7，其余未知；没有可靠写命令，不开放原生风量写入 |
| C07 | 自动温控 `isAutoConditioningOn` / hvacAutoRequest | VSP autoClimateOn；fanAuto 仅相近 | r25 只读 autoClimateOn；不声明独立 fanAuto 或压缩机状态 |
| C08 | 左／右送风方向 | VSP 上／中／下 vents 和 AUTO | 条件；原始枚举不等价于三个布尔位，先核实映射及车型差异 |
| C09 | 前／后窗除霜状态 | VSP 前／后窗 heating | r25 分别只读前／后窗 heating；前除霜不等于最大除霜，后窗不代表镜面加热 |
| C10 | 原始 defrostMode、Swift `defrostOn`、setPreconditioningMax | VSP maxDefrostOn，条件 | r25 从 wire 保留 off / normal / max，maxDefrostOn 仅 max=true；原生写入调用官方 HvacSetPreconditioningMaxAction，车辆蓝牙已连接且本机已有 Driver 身份即可发起，操作结果以车辆回执为准；现场效果待验收 |
| C11 | 内循环、独立 compressor、MAX AC、zonesSynced、fanAuto、ventsAuto | VSP 有定义；当前 BLE 模型缺少直接同义状态 | 保留为“Ultra 有、BLE 证据不足”；不能从相同设温、空调开启或自动模式推断 |
| C12 | 前排座椅加热 0–3、setSeatHeater | VSP seats on + level 0–2 | 条件；先核实 Ultra on/level 与 Tesla off/low/medium/high 的组合编码，不直接 clamp 丢档 |
| C13 | 后排／靠背／第三排座椅加热 | 当前 LIVI 模板只定义前排两个座椅 | 保留；需要真实座位布局和已核实的原生扩展，不能复用前排 IID |
| C14 | 前排座椅通风、autoSeatAndClimate | 现有 Ultra 子集未找到直接等价通风／自动座椅字段 | 保留；不把冷却档位塞到加热档位 |
| C15 | 方向盘加热／自动／强度、雨刷加热、镜面加热 | 当前子集无对应服务 | 保留；不以普通窗加热冒充这些功能 |
| C16 | 驻车温控／dog 等、预处理、HEPA 生化模式 | 当前子集无已核实等价专用控件 | 保留；不等于 auto / AC / 内循环；不擅自扩大 CowPlay 控制白名单 |
| C17 | 高压电池加热、不可供电状态 | 当前子集无同义原生仪表 | 保留；不是发动机 coolant / oil 温度 |
| C18 | Cabin Overheat Protection 模式、能力、阈值、是否制冷及未运行原因 | 当前子集无同义原生控件 | 保留；不等于普通 HVAC 开关或目标温度 |
| C19 | remoteHeaterControlEnabled | 权限／车辆条件辅助信息 | 不能单凭此布尔值授予 Driver 身份或本次 CarPlay 控制权 |
| C20 | ClimateState 车辆采样时间 | VSP／CSM 温度和本机显示的有效性 | CowPlay 已解码；Monitor 持续只读与 Driver 控制授权必须分离，显示可用不代表控制可用 |

### 3.4 胎压

| ID | Tesla BLE 可读数据 | Ultra 可用位置 | CowPlay 当前情况／实施决定 |
| --- | --- | --- | --- |
| T01 | 四轮压力（bar） | VSP tirePressureKpa | 已有 bar × 100 → kPa，逐轮独立缺值 |
| T02 | 每轮 last-seen；分类采样时间 | 新鲜度／传感器状态 | 已保留逐轮时间；官方存在时区误差，未知时钟不伪造实时值，重复旧样本不刷新年龄 |
| T03 | 每轮 hard / soft warning；Swift Tire.hasWarning 合并值 | VSP tirePressureState，条件 | 待接入；必须核实 Ultra enum 含义。只给合并 warning 时不得编造高压／低压方向或严重等级 |
| T04 | 前／后轴推荐冷胎压 | 当前子集无明确同义推荐值特征 | 保留；不能仅按阈值重建厂商 warning，也不覆盖实际压力 |
| T05 | 传感器故障／丢失状态 | Ultra 支持 active / waiting 等状态；当前 Tesla Tire 模型没有完整传感器故障枚举 | 只能发布有证据的可用／等待，不从压力缺失推断故障 |

### 3.5 车身、车辆信息、安全及其他数据

| ID | Tesla BLE 可读数据 | Ultra 可用位置 | CowPlay 当前情况／实施决定 |
| --- | --- | --- | --- |
| B01 | 四门、前备箱、后备箱、锁状态（Closures / VCSEC） | 当前子集无已核实原生车身开闭 UI | 保留；可本机只读，不能冒充已对接原生 Car app 车门图 |
| B02 | 四车窗、天窗状态／开度、Tonneau 状态／开度／运动 | 当前子集未证实 | 按车型保留；不增加车窗／门盖控制 |
| B03 | 哨兵可用／激活、Valet、PIN needed、remoteStart、用户在车／中控屏状态 | 未证实专用原生字段；可明确标注的只读信息行 | 保留；活动状态不等于控制权限，不公开 PIN 或钥匙信息 |
| B04 | 限速设置及范围、家长控制、Chill、安全要求、宵禁 | 未证实专用原生控件 | 保留；“车辆限速设置”不是导航道路限速，不写入导航 speed-limit 字段 |
| B05 | VCSEC sleep / awake、车身、锁与用户存在 | 连接状态／读取调度；部分可只读信息行 | CowPlay 已读 sleep；其余保留。VCSEC 未必含测量时间，不借用 Infotainment 时间 |
| B06 | OTA version、状态、下载／安装百分比、计划时间、预计耗时／警告时间 | 厂商只读信息行／通知，非已证实原生 OTA 控制 | 保留原始 version 语义，不混淆已安装版本与可用更新；不实现安装命令 |
| B07 | VIN | 已由用户提供给连接配置；不是本轮 BLE 自动读出的车型描述 | CowPlay 仅私有配置／脱敏展示；不可写入公开状态日志或截图 |
| B08 | 车型、配置／座位、漆色、轮毂、饰板、车身图片 | VSP 资源／布局有承载能力；上述 BLE 状态模型无完整外观配置 | VIN 解析属于推断，不能冒称车辆上报；不从 TeslaMate／云 API 偷补能力 |
| B09 | key summary / key info：数量、slot、role、form factor、identifier／public key | 本机私有授权诊断，无 Ultra 遥测用途 | 保留查询能力，不向 iPhone 发布整车钥匙清单或自动升级角色 |
| B10 | 附近超充：位置、距离、可用／总／故障桩、功率、关闭／可达、设施／费用／地址 | 未证实原生站点数据注入 | 保留；有 BLE 回复大小限制，不把 metadata 全量轮询；不是车载电池状态 |
| B11 | Ping ID、车辆本地／远端时间戳 | 有界链路诊断／时钟核对 | 不作为车辆状态或自动校时权威 |
| B12 | 制动、安全带、气囊、ABS / ESC、转向灯、灯光、方向盘角度、RPM、油温／冷却液温度、12V 电压、瞬时／平均 EV 能耗 | 部分 Ultra／LIVI 本机有承载；本次 Tesla BLE 模型没有直接同义读数 | 保留缺口；不从车速／功率派生“车辆直读”，不把 EV 效率写成 L/100km |

### 3.6 媒体与音量

| ID | Tesla BLE 可读数据／命令 | Ultra 可用位置 | CowPlay 当前情况／实施决定 |
| --- | --- | --- | --- |
| M01 | 标题、艺人、专辑、电台、来源枚举／名称、A2DP 来源 | VSP Now Playing / Media 可承载部分 | 条件可补；Tesla 内建媒体不等于当前 iPhone CarPlay 播放，不反写覆盖 iPhone 内容 |
| M02 | 播放状态、时长、已播秒数 | VSP 有 playbackState；当前子集未证实时长／进度特征 | 播放状态可评估接入；时长／已播秒数先保留本机，不能把读到的 elapsed 随本机时钟无条件外推 |
| M03 | 当前音量、最大音量、增量、是否允许远程控制；setVolume | VSP volume（模板多音区） | 条件可补；Tesla 单主音量／原始量程与模板百分比、多音区不等价 |
| M04 | 播放／暂停／前后曲目／收藏 | VSP media controls 的部分能力 | 命令库有；不在 CowPlay 当前 HVAC 白名单内，另做显式控制范围和音频路由验证 |
| M05 | AM / FM / DAB 频率、可用电台、Radio 扫描、封面图等 | Ultra 模板有收音机和 artwork；Tesla 上述模型不足以提供调谐器详情或封面图 | 不因“Now Playing source=FM”就声明真实可调收音机，也不把本机资源图片当作正在播放的专辑封面 |

## 4. 能够进入实施的清单

全部条目保留在本文件，未实现项不能在完成首批后删除。后续在“实现”列写对应文件／提交，在“验证”列分别记录本地与现场；合成测试通过不改写现场状态。

| 批次 | 范围与关联 ID | 进入条件 | 实现 | 本地验证 | 现场验收 |
| --- | --- | --- | --- | --- | --- |
| A | 只读 Drive：总里程 D04、电机功率 D03；本机车速 D01／挡位 D02 | 核对字段、单位、负功率；分类失败隔离、时效、断连清失效；不声称原生 speed / gear | 已实现，开发版本 0.0.2-r24 | 见第 8 节 | 未运行 |
| B | 持续只读温度及 HVAC 状态 C01–C05／C20，接回 VSP 当前舱温和 CSM 车外温度 | 复用 Monitor 读取；不把只读温度授予控制权；不伪造独立双区传感器 | 已实现，开发版本 0.0.2-r24；当前舱温仅发布驾驶位 current 特征 | 见第 8 节 | 未运行 |
| C | 胎压完善 T01–T05 | 保留逐轮时间；hard / soft 原始警告及推荐冷压进入只读信息行，pressureState 枚举仍待核实 | 已补齐原始警告、推荐冷压和最后读数显示，见第 11 节 | 合成回归覆盖 | 未运行 |
| D | CSM 充电状态 E03、接口 E04 | 核实充电枚举与接口类型，识别“无数据”和 false；不外推容量 | r25 已实现已确认子集，CCS / NACS 保留未知 | 见第 9 节 | 未运行 |
| E | 有数据的只读扩展 C06–C10／C12，车辆信息 B01–B06，媒体 M01–M03 | 先明确 UI 承载与只读 ownership；逐项解决档位／语义／数据源问题 | r25 部分实现 C06、C07、C09、C10；其余继续保留 | 见第 9 节 | 未运行 |
| F | 新原生控制、位置／路线、媒体控制、更多座位及资源等其余项目 | 必须先补齐可靠协议映射、交互、权限、车型能力与现场验证；不能为凑齐 UI 填模板值 | 未开始 | 未运行 | 未运行 |

当前已实现、须保留并复验：E01/E02 的 batteryLevel 与 rated range，T01/T02 的压力与时效，C01/C02 的受限控制，C03 的范围解码，B05 的休眠探测。新增能力不能以回退这些行为为代价。

## 5. 每批必须满足的验证

1. 只查询对应类别；固定 schema 的请求／响应字段有合成报文测试；缺字段、零值、负功率、NaN、无效／未来／过期时间分别覆盖。
2. 数据沿 `Tesla 解码 → 通用 vehicle 模型 → Feed → VSP / CSM / 网页` 复用；分类失败不使其他类别失效，换车／断连不能继承上次上下文值。
3. VSP 验证声明、读取、订阅、变化通知和失效；只读字段不可写，不可用值不变成演示数据。CSM 验证实际二进制参数与 identification 声明同步。
4. 温控保持 Driver 与 Monitor 身份分离。验证当前会话归属、迟到回复、单次发送、ACK 与真实读回、停止和换车。
5. 前端使用已有共享组件，构建 `web/dist/`；桌面和车机尺寸验证实际渲染、未知／过期值以及控制不误发。按变更范围运行仓库要求的 Rust／页面回归。
6. 现场单列 BLE 授权／原始读数、iPhone Ultra 通道、原生控件是否显示、实际车辆结果与读回。未做实车测试始终保留“未运行”，不以浏览器、本地协议或进程存活替代。

## 6. BLE 字段完整索引

以下附录按 `swift-tesla-ble@9a10b7c` 的公开数据模型逐项记录字段名；包括嵌套对象，不包含私钥、车辆实际值、日志或截图。它用于防止概要表遗漏，不表示 CowPlay 已读取，也不表示每个字段都有 Ultra 映射。主表 E / D / C / T / B / M 给出承载与限制；模型中的可选值缺失不能默认成零。具体枚举值及字段存在性仍以固定版本的 Mapper 和官方 schema 为准。

### 6.1 TeslaVehicleSnapshot（12 个分类的入口）

`TeslaVehicleSnapshot`：

| 字段 | Swift 类型 |
| --- | --- |
| `charge` | `ChargeState?` |
| `climate` | `ClimateState?` |
| `drive` | `DriveState?` |
| `location` | `LocationState?` |
| `closures` | `ClosuresState?` |
| `tirePressure` | `TirePressureState?` |
| `media` | `MediaState?` |
| `mediaDetail` | `MediaDetailState?` |
| `softwareUpdate` | `SoftwareUpdateState?` |
| `chargeSchedule` | `ChargeScheduleState?` |
| `preconditionSchedule` | `PreconditionScheduleState?` |
| `parentalControls` | `ParentalControlsState?` |

### 6.2 ChargeState（E01–E15）

`ChargeState`：

| 字段 | Swift 类型 |
| --- | --- |
| `batteryLevel` | `Int?` |
| `usableBatteryLevel` | `Int?` |
| `batteryRangeMiles` | `Double?` |
| `estBatteryRangeMiles` | `Double?` |
| `idealBatteryRangeMiles` | `Double?` |
| `chargingStatus` | `ChargingStatus?` |
| `chargerVoltage` | `Int?` |
| `chargerCurrent` | `Int?` |
| `chargerPilotCurrent` | `Int?` |
| `chargeCurrentRequest` | `Int?` |
| `chargeCurrentRequestMax` | `Int?` |
| `chargingAmps` | `Int?` |
| `chargerPhases` | `Int?` |
| `chargerPower` | `Int?` |
| `chargeRateMph` | `Double?` |
| `minutesToFullCharge` | `Int?` |
| `minutesToChargeLimit` | `Int?` |
| `chargeEnergyAddedKWh` | `Double?` |
| `chargeMilesAddedRated` | `Double?` |
| `chargeMilesAddedIdeal` | `Double?` |
| `tripCharging` | `Bool?` |
| `superchargerSessionTripPlanner` | `Bool?` |
| `chargeLimitPercent` | `Int?` |
| `chargeLimitStandardPercent` | `Int?` |
| `chargeLimitMinPercent` | `Int?` |
| `chargeLimitMaxPercent` | `Int?` |
| `oneTimeChargeLimitPercent` | `Int?` |
| `chargeLimitReason` | `ChargeLimitReason?` |
| `chargePortOpen` | `Bool?` |
| `chargePortLatch` | `ChargePortLatchState?` |
| `chargePortColdWeatherMode` | `Bool?` |
| `chargePortColor` | `ChargePortColor?` |
| `chargeCableUnlatched` | `Bool?` |
| `connectedCableType` | `CableType?` |
| `fastChargerType` | `FastChargerType?` |
| `fastChargerBrand` | `FastChargerBrand?` |
| `fastChargerPresent` | `Bool?` |
| `scheduledChargingMode` | `ScheduledChargingMode?` |
| `scheduledChargingPending` | `Bool?` |
| `scheduledChargingStartTimeSecondsSinceEpoch` | `UInt64?` |
| `scheduledChargingStartTimeMinutes` | `UInt32?` |
| `scheduledChargingStartTimeAppMinutes` | `Int?` |
| `scheduledDepartureTimeMinutes` | `UInt32?` |
| `offPeakHoursEndTimeMinutes` | `UInt32?` |
| `preconditioningEnabled` | `Bool?` |
| `userChargeEnableRequest` | `Bool?` |
| `chargeEnableRequest` | `Bool?` |
| `managedChargingActive` | `Bool?` |
| `managedChargingUserCanceled` | `Bool?` |
| `managedChargingStartTimeSecondsSinceEpoch` | `UInt64?` |
| `outletState` | `OutletState?` |
| `powerFeedState` | `OutletState?` |
| `outletSocLimitPercent` | `Int?` |
| `powerFeedSocLimitPercent` | `Int?` |
| `outletTimeRemainingSeconds` | `Int64?` |
| `powerFeedTimeRemainingSeconds` | `Int64?` |
| `outletMaxTimerMinutes` | `Int?` |
| `powershare` | `PowershareState?` |
| `homeLocation` | `Coordinate?` |
| `workLocation` | `Coordinate?` |
| `maxRangeChargeCounter` | `Int?` |
| `scheduledDepartureTimeSecondsSinceEpoch` | `Int64?` |
| `preconditioningTimes` | `ChargingTimesSelection?` |
| `offPeakChargingTimes` | `ChargingTimesSelection?` |
| `managedChargingState` | `ManagedChargingState?` |

`ManagedChargingState`：

| 字段 | Swift 类型 |
| --- | --- |
| `chargeOnSolarState` | `ChargeOnSolarState?` |
| `chargeOnSolarGatewayDin` | `String?` |
| `teslaElectricAssetId` | `String?` |
| `minutesToLowerLimit` | `Int?` |

`PowershareState`：

| 字段 | Swift 类型 |
| --- | --- |
| `featureAllowed` | `Bool?` |
| `featureEnabled` | `Bool?` |
| `requestActive` | `Bool?` |
| `type` | `PowershareType?` |
| `status` | `PowershareStatus?` |
| `stopReason` | `PowershareStopReason?` |
| `instantaneousLoadKW` | `Double?` |
| `vehicleEnergyLeftHours` | `Int?` |
| `socLimitPercent` | `Int?` |

### 6.3 ClimateState（C01–C20）

`ClimateState`：

| 字段 | Swift 类型 |
| --- | --- |
| `insideTempCelsius` | `Double?` |
| `outsideTempCelsius` | `Double?` |
| `driverTempSettingCelsius` | `Double?` |
| `passengerTempSettingCelsius` | `Double?` |
| `minAvailTempCelsius` | `Double?` |
| `maxAvailTempCelsius` | `Double?` |
| `leftTempDirection` | `Int?` |
| `rightTempDirection` | `Int?` |
| `fanStatus` | `Int?` |
| `isClimateOn` | `Bool?` |
| `isAutoConditioningOn` | `Bool?` |
| `isPreconditioning` | `Bool?` |
| `hvacAutoRequest` | `HvacAutoRequest?` |
| `climateKeeperMode` | `ClimateKeeperMode?` |
| `isFrontDefrosterOn` | `Bool?` |
| `isRearDefrosterOn` | `Bool?` |
| `defrostOn` | `Bool?` |
| `remoteHeaterControlEnabled` | `Bool?` |
| `bioweaponMode` | `Bool?` |
| `seatHeaterFrontLeft` | `SeatHeaterLevel?` |
| `seatHeaterFrontRight` | `SeatHeaterLevel?` |
| `seatHeaterRearLeft` | `SeatHeaterLevel?` |
| `seatHeaterRearCenter` | `SeatHeaterLevel?` |
| `seatHeaterRearRight` | `SeatHeaterLevel?` |
| `seatHeaterRearLeftBack` | `SeatHeaterLevel?` |
| `seatHeaterRearRightBack` | `SeatHeaterLevel?` |
| `seatHeaterThirdRowLeft` | `SeatHeaterLevel?` |
| `seatHeaterThirdRowRight` | `SeatHeaterLevel?` |
| `autoSeatClimateLeft` | `Bool?` |
| `autoSeatClimateRight` | `Bool?` |
| `seatFanFrontLeft` | `Int?` |
| `seatFanFrontRight` | `Int?` |
| `steeringWheelHeater` | `Bool?` |
| `autoSteeringWheelHeat` | `Bool?` |
| `steeringWheelHeatLevel` | `SteeringWheelHeatLevel?` |
| `wiperBladeHeater` | `Bool?` |
| `sideMirrorHeaters` | `Bool?` |
| `isBatteryHeaterOn` | `Bool?` |
| `isBatteryHeaterNoPower` | `Bool?` |
| `allowCabinOverheatProtection` | `Bool?` |
| `supportsFanOnlyCabinOverheatProtection` | `Bool?` |
| `cabinOverheatProtection` | `CabinOverheatProtectionMode?` |
| `cabinOverheatProtectionActivelyCooling` | `Bool?` |
| `copActivationTemperature` | `CopActivationTemperature?` |
| `copNotRunningReason` | `CopNotRunningReason?` |

### 6.4 DriveState（D01–D06 / D10）

`DriveState`：

| 字段 | Swift 类型 |
| --- | --- |
| `shiftState` | `ShiftState?` |
| `speedMph` | `Double?` |
| `speedMphInteger` | `Int?` |
| `powerKW` | `Int?` |
| `odometerHundredthsMile` | `Int?` |
| `activeRouteDestination` | `String?` |
| `activeRouteMinutesToArrival` | `Double?` |
| `activeRouteMilesToArrival` | `Double?` |
| `activeRouteTrafficMinutesDelay` | `Double?` |
| `activeRouteEnergyAtArrival` | `Double?` |
| `activeRouteCoordinates` | `Coordinate?` |
| `lastRouteUpdateSecondsSinceEpoch` | `UInt32?` |
| `lastTrafficUpdateSecondsSinceEpoch` | `Int64?` |
| `timestampSecondsSinceEpoch` | `Int64?` |

### 6.5 TirePressureState（T01–T05）

`TirePressureState.Tire`：

| 字段 | Swift 类型 |
| --- | --- |
| `pressureBar` | `Double?` |
| `hasWarning` | `Bool?` |
| `lastSeenSecondsSinceEpoch` | `Int64?` |

`TirePressureState`：

| 字段 | Swift 类型 |
| --- | --- |
| `frontLeft` | `Tire?` |
| `frontRight` | `Tire?` |
| `rearLeft` | `Tire?` |
| `rearRight` | `Tire?` |
| `recommendedColdFrontBar` | `Double?` |
| `recommendedColdRearBar` | `Double?` |

### 6.6 LocationState（D07–D09）

`LocationState`：

| 字段 | Swift 类型 |
| --- | --- |
| `latitude` | `Double?` |
| `longitude` | `Double?` |
| `headingDegrees` | `Double?` |
| `gpsAsOfSecondsSinceEpoch` | `UInt64?` |
| `correctedLatitude` | `Double?` |
| `correctedLongitude` | `Double?` |
| `nativeLatitude` | `Double?` |
| `nativeLongitude` | `Double?` |
| `nativeLocationSupported` | `Bool?` |
| `nativeType` | `CoordinateType?` |
| `homelinkNearby` | `Bool?` |
| `locationName` | `String?` |
| `geoLatitude` | `Double?` |
| `geoLongitude` | `Double?` |
| `geoHeadingDegrees` | `Double?` |
| `geoElevationMeters` | `Double?` |
| `geoAccuracyMeters` | `Double?` |
| `estimatedGpsValid` | `Bool?` |
| `estimatedToRawDistanceMeters` | `Double?` |

### 6.7 ClosuresState（B01–B04）

`ClosuresState`：

| 字段 | Swift 类型 |
| --- | --- |
| `frontDriverDoor` | `Bool?` |
| `frontPassengerDoor` | `Bool?` |
| `rearDriverDoor` | `Bool?` |
| `rearPassengerDoor` | `Bool?` |
| `frontTrunk` | `Bool?` |
| `rearTrunk` | `Bool?` |
| `locked` | `Bool?` |
| `windowDriverFront` | `Bool?` |
| `windowPassengerFront` | `Bool?` |
| `windowDriverRear` | `Bool?` |
| `windowPassengerRear` | `Bool?` |
| `sunroofState` | `SunroofState?` |
| `sunroofPercentOpen` | `Int?` |
| `tonneauState` | `TonneauState?` |
| `tonneauPercentOpen` | `Int?` |
| `tonneauInMotion` | `Bool?` |
| `centerDisplayState` | `DisplayState?` |
| `sentryModeActive` | `Bool?` |
| `sentryModeAvailable` | `Bool?` |
| `remoteStart` | `Bool?` |
| `valetMode` | `Bool?` |
| `valetPinNeeded` | `Bool?` |
| `isUserPresent` | `Bool?` |
| `speedLimit` | `SpeedLimitMode?` |

### 6.8 SpeedLimitMode（B04）

`SpeedLimitMode`：

| 字段 | Swift 类型 |
| --- | --- |
| `active` | `Bool?` |
| `pinCodeSet` | `Bool?` |
| `maxLimitMph` | `Double?` |
| `minLimitMph` | `Double?` |
| `currentLimitMph` | `Double?` |

### 6.9 MediaState（M01–M05）

`MediaState`：

| 字段 | Swift 类型 |
| --- | --- |
| `nowPlayingArtist` | `String?` |
| `nowPlayingTitle` | `String?` |
| `audioVolume` | `Double?` |
| `audioVolumeIncrement` | `Double?` |
| `audioVolumeMax` | `Double?` |
| `remoteControlEnabled` | `Bool?` |
| `nowPlayingSource` | `MediaSource?` |
| `playbackStatus` | `PlaybackStatus?` |

### 6.10 MediaDetailState（M01–M02）

`MediaDetailState`：

| 字段 | Swift 类型 |
| --- | --- |
| `nowPlayingDurationSeconds` | `Double?` |
| `nowPlayingElapsedSeconds` | `Double?` |
| `nowPlayingAlbum` | `String?` |
| `nowPlayingStation` | `String?` |
| `nowPlayingSourceName` | `String?` |
| `a2dpSourceName` | `String?` |

### 6.11 SoftwareUpdateState（B06）

`SoftwareUpdateState`：

| 字段 | Swift 类型 |
| --- | --- |
| `version` | `String?` |
| `status` | `Status?` |
| `downloadPercent` | `Int?` |
| `installPercent` | `Int?` |
| `expectedDurationSeconds` | `Int?` |
| `scheduledTimeMs` | `UInt64?` |
| `warningTimeRemainingMs` | `UInt64?` |

### 6.12 ChargeScheduleState（E10）

`ChargeScheduleState`：

| 字段 | Swift 类型 |
| --- | --- |
| `schedules` | `[ChargeScheduleEntry]` |
| `pendingScheduleWindow` | `ChargeScheduleEntry?` |
| `chargeBufferMinutes` | `Int?` |
| `maxScheduleCount` | `UInt32?` |
| `nextScheduleEnabled` | `Bool?` |
| `showScheduleCompleteState` | `Bool?` |
| `timestampSecondsSinceEpoch` | `Int64?` |

`ChargeScheduleEntry`：

| 字段 | Swift 类型 |
| --- | --- |
| `id` | `UInt64` |
| `name` | `String` |
| `daysOfWeek` | `Int32` |
| `startEnabled` | `Bool` |
| `startTimeMinutes` | `Int32` |
| `endEnabled` | `Bool` |
| `endTimeMinutes` | `Int32` |
| `oneTime` | `Bool` |
| `enabled` | `Bool` |
| `latitude` | `Float` |
| `longitude` | `Float` |

### 6.13 PreconditionScheduleState（E10）

`PreconditionScheduleState`：

| 字段 | Swift 类型 |
| --- | --- |
| `schedules` | `[PreconditionScheduleEntry]` |
| `pendingScheduleWindow` | `PreconditionScheduleEntry?` |
| `maxScheduleCount` | `UInt32?` |
| `nextScheduleEnabled` | `Bool?` |
| `timestampSecondsSinceEpoch` | `Int64?` |

`PreconditionScheduleEntry`：

| 字段 | Swift 类型 |
| --- | --- |
| `id` | `UInt64` |
| `name` | `String` |
| `daysOfWeek` | `Int32` |
| `preconditionTimeMinutes` | `Int32` |
| `oneTime` | `Bool` |
| `enabled` | `Bool` |
| `latitude` | `Float` |
| `longitude` | `Float` |

### 6.14 ParentalControlsState（B04）

`ParentalControlsState`：

| 字段 | Swift 类型 |
| --- | --- |
| `active` | `Bool?` |
| `pinSet` | `Bool?` |
| `settings` | `ParentalControlsSettings?` |

`ParentalControlsSettings`：

| 字段 | Swift 类型 |
| --- | --- |
| `speedLimitEnabled` | `Bool?` |
| `maxLimitMph` | `Double?` |
| `minLimitMph` | `Double?` |
| `currentLimitMph` | `Double?` |
| `chillAccelerationEnabled` | `Bool?` |
| `requireSafetySettingsEnabled` | `Bool?` |
| `curfewEnabled` | `Bool?` |
| `curfewStartTime` | `Int?` |
| `curfewEndTime` | `Int?` |

### 6.15 BodyControllerState（B01 / B02 / B05）

`BodyControllerState`：

| 字段 | Swift 类型 |
| --- | --- |
| `closures` | `ClosureStatuses` |
| `lockState` | `LockState` |
| `sleepStatus` | `SleepStatus` |
| `userPresence` | `UserPresence` |
| `tonneauPercentOpen` | `UInt32?` |

`BodyControllerState.ClosureStatuses`：

| 字段 | Swift 类型 |
| --- | --- |
| `frontDriverDoor` | `ClosureState` |
| `frontPassengerDoor` | `ClosureState` |
| `rearDriverDoor` | `ClosureState` |
| `rearPassengerDoor` | `ClosureState` |
| `rearTrunk` | `ClosureState` |
| `frontTrunk` | `ClosureState` |
| `chargePort` | `ClosureState` |
| `tonneau` | `ClosureState` |

### 6.16 KeyWhitelistInfo（B09）

`KeyWhitelistInfo`：

| 字段 | Swift 类型 |
| --- | --- |
| `numberOfEntries` | `UInt32` |
| `entries` | `[KeyIdentifier]` |
| `slotMask` | `UInt32` |

`KeyWhitelistInfo.KeyIdentifier`：

| 字段 | Swift 类型 |
| --- | --- |
| `publicKeySha1` | `Data` |

`KeyWhitelistEntry`：

| 字段 | Swift 类型 |
| --- | --- |
| `keyIdentifier` | `KeyWhitelistInfo.KeyIdentifier?` |
| `publicKey` | `Data?` |
| `formFactor` | `KeyFormFactor?` |
| `slot` | `UInt32` |
| `role` | `KeyRole` |

### 6.17 NearbyChargingSites（B10）

`NearbyChargingSites`：

| 字段 | Swift 类型 |
| --- | --- |
| `timestampSecondsSinceEpoch` | `Int64?` |
| `superchargers` | `[Supercharger]` |
| `congestionSyncTimeSecondsSinceEpoch` | `Int64` |

`NearbyChargingSites.Supercharger`：

| 字段 | Swift 类型 |
| --- | --- |
| `id` | `Int64` |
| `name` | `String` |
| `location` | `Coordinate?` |
| `distanceMiles` | `Float` |
| `availableStalls` | `Int32` |
| `totalStalls` | `Int32` |
| `outOfOrderStallsNumber` | `Int32` |
| `outOfOrderStallsNames` | `String` |
| `maxPowerKw` | `Int32` |
| `siteClosed` | `Bool` |
| `withinRange` | `Bool` |
| `amenities` | `String` |
| `billingInfo` | `String` |
| `billingTime` | `String` |
| `streetAddress` | `String` |
| `city` | `String` |
| `district` | `String` |
| `state` | `String` |
| `postalCode` | `String` |
| `country` | `String` |

### 6.18 PingResult（B11）

`PingResult`：

| 字段 | Swift 类型 |
| --- | --- |
| `pingID` | `Int32` |
| `localTimestampSecondsSinceEpoch` | `Int64?` |
| `lastRemoteTimestampSecondsSinceEpoch` | `Int64?` |

### 6.19 Coordinate（D06–D09 / E13 / B10）

`Coordinate`：

| 字段 | Swift 类型 |
| --- | --- |
| `latitude` | `Double` |
| `longitude` | `Double` |

索引校核：19 个模型文件，29 个含公开存储字段的结构，320 个带结构路径的字段条目。父对象与子对象分别计数；这不是 320 个独立传感器或已实现功能。

## 7. 协议原始信息与 Swift 公开模型之间的损失

附录的“模型字段完整”不等于“原始协议信息完整”。Rust 接入以下项目时应直接核对官方 schema，不能只照搬 Swift DTO：

| 信息 | wire 中的证据 | Swift 公开模型现状 | 实施约束 |
| --- | --- | --- | --- |
| 分类采样时间 | ChargeState.timestamp(44)、ClimateState.timestamp(33)、LocationState.timestamp(11)、ClosuresState.timestamp(2000)、TirePressureState.timestamp(1)、MediaState.timestamp(1)、MediaDetailState.timestamp(1)、SoftwareUpdateState.timestamp(108) | 上述对应公开模型未完整投影分类 timestamp；Location 的 gpsAsOf 和 Tire 的 lastSeen 是另外的时间，不能混作分类时间 | 各类别分别解码原始时间，未知不能用本机接收时间伪装；若车辆未返回则明确不可确认新鲜度 |
| 纳秒精度 | google.protobuf.Timestamp.seconds / nanos | 已投影的 Drive／计划类等只保存秒；会丢失亚秒精度 | Rust 现有解码按秒和纳秒转换毫秒，继续保留并验证范围 |
| 普通／最大除霜 | ClimateState.defrostMode 的 off / normal / max | `VehicleSnapshotMapper.mapDefrost` 把 normal 与 max 都变为 `defrostOn=true` | 不能据该 bool 宣称 maxDefrostOn；保留原始模式再映射 C10 |
| 四轮 soft / hard warning | TirePressureState 的 8 个独立 warning 字段 | `Tire.hasWarning` 合并两种 warning；不再保留二者各自的值 | 新增时保留原始可选标志，未知／false 分开；不凭合并值虚构严重等级或高低压力方向 |
| 未上报与默认值 | 绝大部分车辆状态使用 optional oneof；附近超充等部分原始字段是普通 proto3 scalar | 多数模型用 nil，但 NearbyChargingSites.Supercharger 等是非可选标量，可能出现协议默认的 0／空串 | 不把默认 0 个空桩、0 kW、空地址或默认状态当作已证实的测量／能力 |
| 单位与推导来源 | DriveState 的到达能量只有字段名，注释／应用投影存在不同单位说法；车型／外观也有 VIN 或 TeslaMate 来源 | 上层展示模型可能附带比原协议更强的解释或推断 | 仅在单位与来源核实后接入；“App 能显示”不等于“BLE 直接上报” |

实施更新规则：状态变更以主表 ID 和第 4 节批次为索引，新增或明确不支持的能力都保留原条目与依据。若以后更换协议 pin，重新比较 schema 和模型索引，再更新结论；不靠删掉未实现项使清单看似全部完成。

## 8. 首批核心显示增量

本节记录开发版本 `0.0.2-r24` 的核心显示增量，不把基线表中尚未接入的其他条目标为完成。版本延续相同持久状态格式，兼容清单包含 r23；设备安装不等于车辆能力完成现场验收。

| 输出 | 首批数据与行为 |
| --- | --- |
| CowPlay 车辆管理、管理页及 LuCI | 优先显示电量、额定续航、总里程、挡位、车速、驱动功率、车内／车外温度与双区目标温度，其后显示四轮胎压；各页面复用当前 Feed 和相同采样时效 |
| Ultra VSP | 新增真实总里程、电机功率和一个共用舱温对应的驾驶位 current 特征；不声明独立副驾温度传感器，不声明已支持原生车速／挡位 |
| 共用 iAP2 CSM | 车外温度的 capability 声明与参数 4 编码同步；数据缺失／过期时不发伪造零值。省略可选参数是否能清除 iPhone 已显示的旧温度尚未证实，须现场核对 |
| 时效 | 车速／挡位／功率 10 秒，总里程／温度／原有电量与续航 30 秒，胎压维持 120 秒；车辆采样时间未知、未来超界、过期或来源断开时不显示为当前测量；真实零值和负回收功率保留 |
| 连接与权限 | 四类读取独立退避；新增类别被拒绝、权限／旧固件不支持时仅降级该类。Monitor 温度不授予 Driver 或原生会话控制权；已有受限控制仍单次发送并真实读回 |
| 温度一致性 | 同时有 Monitor 与 Driver 新鲜测量时，原生显示选择采样较新的完整状态；有有效 Driver 和会话授权后，单区写入也从相同状态补全另一侧，不恢复另一侧旧温度 |

本地组合验证（2026-11-14）：

| 验证入口 | 结果与范围 |
| --- | --- |
| `cargo test --workspace --locked` | 533 通过、0 失败、2 个既有环境用例 ignored（外网 ACME staging、隔离 Linux/NSS 浏览器贯通）；使用允许本机 socket 的环境 |
| `cargo check --workspace --locked --no-default-features` | 通过，共享模型在禁用 Tesla 功能时仍可构建 |
| `python3 scripts/test-tesla-session.py` | 通过；生产 Manager／worker／加密协议和合成 BlueZ 对端，覆盖 Monitor 新数据、Driver 身份隔离、单次控制／ACK／读回和继续监测 |
| `npm run build --prefix web` | 锁定 TypeScript／Vite 依赖构建通过，`web/dist/` 由构建生成 |
| `node scripts/test-tesla-settings-web.mjs` | 通过；车机设置页核心读数、真实零值、过期／未知采样隐藏、授权与草稿隔离；1254×784、800×480、1920×1080、390×844 等合成页面 |
| `node scripts/test-tesla-management-web.mjs` | 通过；管理页和官方 LuCI 运行时均显示新增读数、精度一致、只读不解锁控制、过期隐藏；1280×720、800×480、390×844；无浏览器错误／警告 |

上述结果不包含真实车载 BLE 或 iPhone 原生 Ultra 绘制。

未满足项：真实车辆 Monitor 权限是否返回这些类别、各车型数值／采样时钟、iPhone 原生布局／显示、CSM 旧值清除和长期运行均未现场验收。后续 C–F 批次及主表其他未接入项继续保留；本增量没有扩展车辆控制命令白名单。


## 9. 原生温控与充电增量

开发版本 `0.0.2-r25` 延续持久状态格式，兼容 r24。车辆命令使用 Tesla 官方 schema；CarPlay 使用已有 VSP 原生控件，没有新增网页最大除霜按钮或自定义温控应用。Ultra 实现依据已固定的 LIVI 协议资料，不声称经过 Apple 官方认证或全量协议验证。

| 范围 | 行为与边界 |
| --- | --- |
| 原生最大除霜 | VSP `maxDefrostOn` → Tesla `HvacSetPreconditioningMaxAction`（action 12）；normal 与 max 分开，缺少 defrostMode 时拒绝写入；不设置 manual override。命令单次发送，ACK 与实际读回分别判断 |
| 会话授权 | 旧页面／旧 API 授权仅允许开关与温度；新版确认明确包含最大除霜，携带 `max_defrost=true`。撤销、重授权、换手机或换车会取消旧请求；旧后台读回不能撤销新授权，旧成功缓存不能绕过当前范围 |
| 只读温控 | 自动空调、0–7 风量、前后窗加热来自新鲜原始状态；声明只读、过期失效。拒绝写入不会触发派生状态变化或通知；不声明独立自动风量、座椅／方向盘加热和压缩机控制 |
| 充电 | CSM 参数 25 使用单字节 bool，只有 Charging=true；28 使用单字节已核实接口枚举，仅正在充电且接口明确时发布。0 是 CCS1，不能用来清除接口或表示断开 |
| 未知与失效 | 沿用 30 秒采样时效和类别失败隔离；无法确认接口或缺少阶段则省略相应参数。CSM 省略参数是否清除 iPhone 旧值仍待现场验收，不把省略等同于原生清空 |
| 继续保留 | 座椅 Tesla off/low/medium/high 与模板 0–2 无可靠完整等价，不裁档；CCS/NACS、TPMS 告警、车身、媒体、位置及其它批次仍在主表中，未标为完成 |

本地验证覆盖官方命令报文、模式与接口枚举、未知／冲突／缺字段、原生配置／读写／订阅／失效、只读副作用、旧授权兼容、范围缩减取消排队命令、迟到响应和加密会话。实际车辆 BLE、原生 CarPlay 布局、除霜效果和 CSM 旧值清除须单列现场结果，不能用合成对端替代。


## 10. 原生应用结构与异步界面边界

`0.0.2-r28` 保留固定上游的完整 Climate／seats 服务图和顺序，包括不可用的字段。仅空调开关、目标温度和最大除霜允许原生写入；其余未接入项只读、禁用并允许无效值，不能把模板数值发布为测量。副驾 current 特征仅为完整温区结构保留，禁用且无读数，不表示新增独立舱温传感器。

Radio 保留 audio／media／Now Playing 及控制声明的原生结构，但未接入的调谐／播放命令返回不支持，不入车辆操作队列。来源保持不可用、列表为空，音量和频率保持未知，不编造电台。完整声明不能替代广播应用的现场验收或真实收音机后端。

数据读取由服务任务异步执行；页面与 CarPlay 消费共享快照。管理页不再为已到达的 Tesla 快照等待无关主机／蓝牙状态；LuCI 首次绘制和刷新优先显示 Tesla 数据，主机状态在后台补充，失败明确显示未知，旧操作响应仍须隔离。

VSP 对同一网络读取中合并的请求逐包发送排队回复，避免在返回事件循环前自行填满回复队列而关闭通道。保留队列容量与既有写入超时；这不等于消除所有跨通道背压。回归覆盖单个加密帧中 17 条读取的回复顺序及后续通道存活，并验证车辆读回持续未完成时视频、心跳、触控仍可独立交付。

现场边界：温控页面在恢复完整结构后的试装中已实际打开；车辆无新鲜 BLE 读数时只呈现可用设置，不能用零值制造仪表。广播显示与真实车辆控制仍须分项验收，不能用单元测试或通道建立替代。


### r29 的缺测表示兼容验证

仅对已声明、车辆拥有、允许无效值且当前缺测的特征，read / register 返回 OPACK `null`，与既有失效通知一致；未知 IID 和手机拥有的未设置字段继续返回原错误。不写入缓存或 initialValue，也不把广播来源设为可用。此项偏离固定上游的缺测读取方式，必须与广播根因和真实广播后端分开验证；不能仅凭 Null 一致性回归就声称 Radio 已恢复。


## 11. 协议核对与最后读数显示

展示保留同一车辆最后收到的有效字段，并分别提供原始车辆采样时间、接收时间和过期／时钟未确认状态。分类失败、字段缺失、断连和同车重建链路不会清除历史；更换车辆时清除历史。历史只保存在进程内，不写入车辆身份、配对或配置文件。未收到的字段保持未知；后续部分回复不借用新包时间更新旧字段。

控制继续检查独立 Driver 授权、当前 CarPlay 会话授权、车辆上下文、新鲜状态及有效温度范围。历史显示不授予控制权；ACK 不刷新测量时间。时间比较同时考虑接收先后，未来／未确认时钟不会阻挡后续正常读数，同秒旧 Driver 状态不会覆盖较新 Monitor 读数。

| 协议核对 | 固定来源与实际编码 |
| --- | --- |
| 空调开关 | 官方 `VehicleAction.hvacAutoAction` 10，`power_on` 1 |
| 双区温度 | 官方 `hvacTemperatureAdjustmentAction` 14，驾驶／副驾摄氏度 6／7；`level.TEMP_MAX` 与固定官方 Go 编码一致，不能仅因 Swift 省略该字段就改写 |
| 最大除霜 | 官方 `hvacSetPreconditioningMaxAction` 12，`on` 1；不设置 manual override；normal 与 max 保持分开 |
| 胎压 | `TirePressureState` 压力 2–5 为 bar，换算 kPa；逐轮 last-seen 6–9；分类 timestamp 1 单独用于 warning／推荐值，不替代轮胎采样时间 |
| 胎压补齐 | hard warning 10–13、soft warning 14–17 保留独立可选布尔值；推荐前／后冷胎压 18／19 从 bar 换算 kPa；未上报与 false 分开 |

`tesla-ble@d0605400` 的实际操作路径是 `ClimateView → sendClimateCommand → VehicleManager.sendAndRefresh → TeslaVehicleClient.send`，命令后刷新 climate。App 温度加减同步左右且固定裁到 15–28°C；CowPlay 使用车辆范围并保留未修改温区。App 最大除霜显式使用 `manualOverride=true`，CowPlay 维持 false；App 将 normal/max 合并显示，CowPlay 保留原模式。上述差异分别保留控制范围和原始语义，不因上层 App 投影而扩大命令权限。

上述命令对应 [固定 Swift 库编码](https://github.com/helloworlde/swift-tesla-ble/blob/9a10b7c9633f211fbcbafe86ce6c5977ea000a53/Sources/TeslaBLE/Commands/Subcommands/ClimateEncoder.swift)、[固定官方命令实现](https://github.com/teslamotors/vehicle-command/blob/0a582da430c4aca6d397fb6cbed5b4d6bb380125/pkg/vehicle/climate.go)及 [固定官方车辆 schema](https://github.com/teslamotors/vehicle-command/blob/0a582da430c4aca6d397fb6cbed5b4d6bb380125/pkg/protocol/protobuf/vehicle.proto)。不新增未经核实的座椅档位、pressureState 高低压／严重程度或通用车辆写命令。

| 提供路径 | 行为 |
| --- | --- |
| 原生 VSP 仪表 | 电量、额定续航、总里程、驱动功率、四轮胎压及已接入的温控读数保留最后值；失去新鲜胎压时传感器状态转为 waiting，压力值仍可读取／订阅 |
| 原生 CarPlay 厂商设置 | 复用既有只读信息行类型，按九类承载全部 34 个已解码字段，每个字段附自己的最后更新时间及过期状态；车速、挡位、车外温度、温度范围、充电阶段／接口、风量／自动温控／除霜和胎压原始警告／推荐值也在此提供，不猜测专用仪表 IID |
| 共用 iAP2 CSM | 电量、额定续航、车外温度和充电状态取展示快照；充电阶段和接口来自同一完整原始回包，不把历史接口拼接到新的未知连接。CSM 没有已核实的逐字段时间参数，时间通过 VSP 信息行提供；仍不使用虚构 connector 值清空旧显示 |
| 网页与 LuCI | 同一字段保留数值、零值、false 与更新时间；过期、采样未知和断连时显示原因，已有草稿与控制校验保持独立 |

本节只声明上述四类读取中已解码字段的承载；第 3、6 节中其余 BLE 模型与能力条目继续保留。字段已提供给协议不等于 iPhone 已完整绘制信息行，实际车型、原生布局、长文本展示及长期运行仍需现场验收。
