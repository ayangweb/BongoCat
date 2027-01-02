# Technical Design

状态：架构决策稿，Phase 0 证据补齐与 Phase 1 渐进实现并行
最后更新：2026-10-15
首发平台：Windows 10 1903+、macOS 12+
后续平台：Linux（首发后评估）

> BongoCat 采用单一 Rust 应用。GPUI 负责设置界面，Rust 平台模块直接负责输入、窗口、系统集成和 GPU 渲染。

## 1. 设计结论

```text
Rust 2024 edition application
├── GPUI                         设置、模型管理、快捷键和诊断 UI
├── Product Runtime              状态、输入语义、动画和配置协调
├── Live2D Runtime               模型、动作、表情、物理和音效
├── Windows Backend              windows-rs、Raw Input、gilrs/WGI、D3D11
├── macOS Backend                objc2、CGEventTap、gilrs/IOHID、Metal
└── Shared Assets / Fixtures     模型、schema、本地化和测试数据
```

主要决策：

- BongoCat 自有应用代码统一使用 Rust。
- Windows 只发布 `x86_64-pc-windows-msvc`，不构建或发布 x86 与原生 ARM64；Windows on ARM 通过系统 x64 仿真运行该构建。
- GPUI 只负责常规设置 UI，不承担模型渲染。
- 模型窗口由 Rust 平台模块直接创建和管理，与 GPUI 设置窗口共享同一应用生命周期。
- Windows 模型窗口支持透明桌宠与普通窗口模式（ADR-0089）。普通窗口使用系统标题栏、等比例
  resize 边框、最小化/关闭按钮和不透明 D3D11 HWND swap chain，支持窗口捕获。背景为用户选择的
  RGB 纯色，默认绿色；模型自带背景和绘制层次保持不变。模式与背景通过既有 revision-checked
  overlay command 持久化，缺失新字段的 v1 数据仍按桌宠默认启动，macOS 不应用这两项。
  普通窗口暂停点击穿透、悬停/空闲隐藏、不透明度及圆角裁剪，不改写桌宠偏好。关闭隐藏模型窗口，
  不提前销毁 renderer 的 HWND；客户区几何用于 renderer 和持久化，最小化不写入 shell 的占位坐标。
  Windows 两种呈现共用客户区尺寸规则，保留未取整的模型画布宽高。数字及手势缩放按当前 DPI、
  100% 时 350 逻辑像素的基准宽度计算绝对尺寸；恢复、模式和模型切换保留客户区宽度，再按
  画布推导高度。尺寸上下限统一作用于比例，不分别截断两轴；系统边框在最后计算。原生尺寸
  变更及 DPI 建议矩形同样经过该规则，避免系统标题栏最小宽度再单独改动一轴。renderer 跟随
  实测客户区尺寸，最小化期间更新恢复几何；边框拖动回写的百分比再次应用时不叠加缩放。
  只有实际改变客户区尺寸的系统 resize 操作回写缩放；移动窗口（包括跨屏 DPI 调整）、未改变
  尺寸或取消的 resize 不回写缩放，不把恢复的窗口几何误当作新缩放比例。
  模型切换在原 HWND 上 prepare/validate/commit，失败保留当前可捕获模型；改变颜色、缩放和置顶
  同样不替换捕获目标。模式切换需要重建对应呈现资源。
- Windows 使用 D3D11，macOS 使用 Metal；首发不为了未来 Linux 强行统一 GPU backend。
- Windows 键鼠输入优先评估成熟输入库；若没有方案能同时满足事件边缘完整性、系统状态校正、
  Raw Input 设备语义和已确认的生命周期复位不变量，则直接使用 `windows-rs` 实现最小适配层，
  从架构上避免 issue #47 的永久卡键。
- macOS 输入优先评估成熟输入库；若没有方案能同时满足 listen-only CGEventTap、TCC 权限状态、
  tap 恢复和左右修饰键状态校正，则直接使用 `objc2` 封装最小适配层。
- 双平台手柄 backend 固定使用 `ayangweb/gilrs` 精确 commit：Windows 为 WGI，macOS 为 IOHID；
  `bongocat-platform` 只保留强类型事件/axis、连接 generation、Reset 重播和产品阈值适配，所有
  驱动、mapping 与 backend 生命周期修复进入 fork（ADR-0066）。
- 官方 Cubism Core 是预编译厂商二进制，是“应用代码纯 Rust”的唯一 FFI 例外；BongoCat 业务逻辑不得进入 SDK bridge。
- Linux 不进入首发范围，但共享业务 crate 不得依赖 Win32/AppKit 类型，不得故意封死后续 backend。

## 1.1 插件系统

- 插件专属业务与系统适配由插件自身持有，不依赖应用平台 crate；宿主只提供通用通信、输入活动统计、存储和展示能力。
- 插件是**独立 Rust 进程**，以版本化 JSON 协议（`bongocat-plugin-sdk`）与主程序通信；
  插件不进入主程序进程，也不共享 Rust ABI，因此插件与主程序的编译器和链接布局互不影响。
- 插件以 ZIP 包分发，包内含 `plugin.json` 清单与入口可执行文件，开发与发布使用同一形状。
  安装按 `<plugin_dir>/packages/<id>/<version>/` 落盘并以 `current` 指针原子切换，插件数据
  独立存放在 `<plugin_dir>/data/<id>/`：卸载只删除可执行文件并保留数据。
- `bongocat-plugin-manager` 负责包发现（`plugin.json` 清单）、ZIP 解包校验（路径安全、解压
  体积与条目上限）、安装/卸载/重置生命周期（discover → enable → configure/tick → disable →
  shutdown）、协议帧大小上限、请求/响应超时和单个进程的故障隔离。
- `bongocat-plugin-service` 是插件在应用内唯一的 owner：设置窗口只是它的一个客户端，关闭设置
  窗口不影响插件继续运行、继续 tick 和继续更新模型窗口。
- 插件自持业务规则、默认值、校验和持久化状态；主程序只通过 `HostMessage` 发送 start / tick /
  action / configure / reset / pause / resume / stop，并消费插件发布的 `PluginOutput`。
- 插件用有界、声明式的 `UiNode` 树描述模型窗口内容与设置面板。协议只有一种当前形状：
  `UiNode::Button` 必然携带 `icon` 与 `loading`，`UiNode::Select` 必然携带 `preview` 且每个选项
  必然携带 `group`，`PluginOutput::errors` 与清单的 `localizations` 必然存在；主程序不补默认值、
  不做旧帧兼容。插件中心身份图标固定为
  清单声明的本地 PNG，由目录单独投影 `icon_url`：Development 指向构建产物中的本地文件，
  Production 指向 GitHub Release 中与插件版本同名的独立 PNG 资源；两者都复用目录的代理顺序。
  Production 图标由插件服务按插件版本异步预取到当前环境的插件缓存，原子写入并在后续启动直接
  使用本地路径；预取失败保留远程地址。卡片不使用字体或 Emoji 回退，也不依赖插件是否已安装。
  加载期间显示与图标同尺寸的主题骨架，无法加载时显示静态中性占位，不推断或伪造插件身份。
  主程序按 anchor 渲染到模型窗口，配置界面渲染到插件中心。
  模型窗口 HUD 将相邻动作按钮横向分组，复用组件尺寸约定，主操作为柔白底深色文字、次操作为炭灰底白字，文字水平垂直居中，保留边框且不绘制按钮图标；
  平台 adapter 将可交互时的指针转换为 device 坐标，共享 overlay 状态仅在 Hover 目标变化时更新纹理，
  离开后恢复原图，不改变点击目标或发送业务动作。
- 插件中心复用模型库页的响应式网格：同一套“窗口宽度 → 列数”规则、同一个滚动网格与行模板，
  只是卡片列宽下限按插件卡片的内容取更高值；两处目录对“一行放几列”保持一致。
- 插件中心使用统一卡片：图标、名称、版本和设置入口在顶部，描述与配置在中部，底部左侧使用
  GPUI Kit `Switch` 启用/禁用，右侧集中展示带 Tooltip 的图标操作按钮。每个操作按钮都使用
  与自身含义匹配的图标：包生命周期由主程序映射，插件发布的按钮由插件在 `UiNode::Button`
  上声明 `ActionIcon`，未声明的按钮保留中性图标；主程序不从插件 ID、action ID 或译文标签
  推断业务语义。按钮标签（含设置面板中的按钮）仍作为 Tooltip。窄卡片中的操作区允许换行。
  页头只保留主按钮“更新全部”，不提供手动刷新入口，不再显示说明容器；有可用更新的卡片在
  已安装版本旁显示更新徽标，没有可更新插件时页头不显示“更新全部”。“更新全部”串行复用单个
  插件的安装/更新命令，失败项不阻塞其余插件并以通知报告，可再次重试；底部操作区作为一个
  整体换行，整枚图标按钮不会越过卡片边界。手动安装/更新按插件独立跟踪，不同插件可并行下载；
  同一插件的生命周期操作在其安装任务结束前保持禁用，其他插件不受影响。目录发现任务与安装任务
  分离，卡片已经可见时目录刷新不会禁用其他插件的安装按钮。颜色、圆角和控件尺寸来自现有主题与
  组件默认值。
- 正在执行的操作由控件自身表达：按钮切换为 Loading 并禁用，插件侧持续进行的工作通过
  `UiNode::Button::loading` 由插件上报，不再发布进度占位文本；
  不能旋转的 `Switch` 在命令进行中保持惰性。窗口侧为每个已发送命令记录在途状态，回复到达即
  清除，因此一个命令只影响发起它的那个控件。
- 每个已安装且启用的插件在卡片头部有独立的设置入口，以 Modal 打开该插件自己的配置面板；面板按
  插件发布的顺序渲染 Toggle、Integer、Select、Button、IconText 与文本节点，控件直接写回插件的 typed
  command，插件被卸载、关闭或故障时面板随之关闭。`UiNode::Select` 连同自己的选项列表一起
  发布，选中值必属于该列表；选项可携带插件本地化的分组标题，主程序仅在全部选项都声明了分组时
  复用 GPUI Kit 的 Group delegate 展示分组，否则保持平面列表，不为未声明分组的选项补造标题；
  下拉在面板存续期间只刷新不重建，避免关闭用户已展开的菜单。各插件
  的入口位置与交互完全一致。Select 可用 `preview: true` 声明悬停试听，通过非持久化的
  `Preview { key, value }` 请求插件；普通下拉仍只在确认时写配置。悬停请求仅保留最新待处理选项，
  离开选项或关闭面板后丢弃尚未发送的请求，避免快速移动时积压、乱序。
  音效插件不再提供独立试听按钮；新试听替换旧声音并复用输出设备，试听播放期间抑制正常输入
  音效但继续更新输入基线，播放结束后恢复，不重放期间的输入；暂停或静音时不打开音频设备。
  “跟随”试听设备当前音效，没有弹起录音的选项保持静音，试听不修改配置或正常输入的冷却时间。
- 插件运行时错误通过 `PluginOutput.errors` 发布稳定 ID 与插件本地化文案；设置窗口将其、插件加载故障、中心操作失败和模型窗口交互失败统一转换为全局 `Notification`，并按插件与错误 ID 去重。`UiNode::Text` 只表示普通状态，不得作为错误占位或页面错误条直接展示。
- 插件名称、描述与界面文案由插件自身拥有：清单通过 `localizations` 提供按语言标签的
  name／description（英文同样在该映射内，是唯一的文案来源），`localized_views_v1` capability
  声明插件会本地化自己发布的视图，主程序用应用配置解析后的语言经 `HostMessage::Locale` 告知
  插件，启动时在打开窗口前初始化，语言修改成功持久化后同步，不依赖设置窗口渲染；之后启用或
  重启的插件在启动时收到当前语言。插件中心自身的框架文案仍取自 `bongocat-i18n` 目录；未声明
  capability 的插件不接收该消息。
- 插件统一仅支持简体中文（`zh-CN`）与英文，自动跟随应用语言，不提供独立语言配置；其他应用
  语言统一回退英文。清单没有完整中文名称或描述时，整组文案和发布的视图均回退英文，不逐字段
  拼接中英文；语言条目缺少 name 或 description，或带有未知字段，属于无效清单，主程序不做补全。
  不改变主程序支持的语言范围。
- 模型窗口的插件内容由平台 overlay 合成为独立 HUD 图层（macOS Metal、Windows D3D11），与模型
  画面同帧绘制；图层携带命中区域，点击经平台窗口消息路由回插件。只有非 Loading 的 Button
  与 Toggle 可交互，分别发送 Action 与布尔配置修改；Integer、Select 在该窗口只作展示。
- 插件按需分发：清单与包来自 GitHub release 资源，复用 `bongocat-update` 的代理前缀、
  HTTPS 与 Minisign 校验；主程序安装包不预置插件资源。
- 插件 SDK、官方插件源码、ZIP 打包、签名工具和插件发布工作流都是本仓库的 workspace 成员；
  插件仍以独立可执行进程运行，主应用的安装包不包含插件源码或插件资源。Development 的
  `just dev` / `just dev-smoke` 由 `tools/dev_plugins.py` 直接构建当前主机平台插件到
  `target/plugin-dev`，再以 `BONGOCAT_PLUGIN_DEV_DIRECTORY` 注入应用。
  Development 启动后由产品自身的安装目录发现可用插件，不自动安装或重新安装已卸载的插件。
  生产环境从 `plugin-catalog` 分支的签名 `plugins.json` 发现列表；两个环境复用插件中心的
  安装、更新、启用、禁用和卸载路径。
  清单按插件 ID 选择最新兼容版本，展示已安装/可用版本；网络与目录 IO 不阻塞 tick/action owner。
  番茄时钟、按键音效、输入法状态均声明 `app_versions: ">=2.3.1"`，不限制应用的最高版本。
  Production 不读取本地目录。插件 Release 使用 `plugins-v*` tag，并显式保持非 Latest；
  各平台 ZIP 位于对应不可变 Release，签名 catalog 在 Release 重新下载校验通过后写入
  `plugin-catalog` 分支。未发布签名资源时显示可重试错误，不回退到未签名数据。
- 首个验证插件是番茄时钟（#996）：它在模型窗口显示独立倒计时区域，并与插件的开始、暂停、重置
  保持同步。按键音效（#90，英文名 Key Sounds）也作为独立插件维护音频、音量、
  限流和设备生命周期；鼠标音效在新建、重置配置或缺少对应字段时默认开启，保留已保存的关闭选择；runtime
  提供去重后的输入活动计数（键盘按下／弹起、鼠标按下／弹起四个设备总数，以及空格、主键盘／小键盘
  回车、退格、Tab、左右 Shift、左 Control 的按下／弹起子集），service 经 `input_activity_v1`
  capability 发送合并的单调计数，不传递字母、符号、文本、指针位置或鼠标按钮身份。
  该插件把音效资源编译进自身可执行文件，离线可用，并分别按键盘、鼠标解析音效选择；
  按下与弹起共用设备级音效包，自定义音效与按动作拆分后续再扩展。
  输入法状态（#849，Input Source）独立读取平台输入源，支持始终显示图标与名称或仅在切换后
  显示 1–10 秒；新建、重置或缺少显示方式时默认始终显示，保留已保存的显示方式。设置弹框不展示
  当前输入法预览，只提供显示方式、按需显示的时长及不可用／暂停状态；图标与名称仅在模型窗口展示。
  macOS 使用 TIS 通知，优先采用系统输入法菜单所用的图标，TIS 图标
  URL 仅作输入法自带图标的后备；Windows 由 HKL 判定语言、由会话活动输入法配置判定输入法：
  每次读取新建并随即释放 TSF 配置管理器后读取（长期持有会被冻结在创建时的状态，这正是
  以往必须重启才能更新显示的原因），名称与图标取自该配置自身注册，切换在下一次读取内即
  生效；首版只显示输入法本身，不显示同一输入法内的中／英模式；纯键盘布局按布局注册表
  命名且不套用会话输入法，其图标位置采用系统同样的三字母语言缩写（如 `ENG`），不自造徽标。
  平台未提供图标时显示名称徽标。不读取文本、不切换输入法、不增加输入权限。
  macOS 由 TIS 通知驱动、以 sequence 0 主动推送；Windows 没有能到达后台进程的同类通知
  （同窗口内切换输入法既不触发前台钩子，也不回调后台线程的 TSF 激活 sink），因此仍在宿主
  tick 内读取，切换在下一个 tick 内生效。
  SDK 的有界 `IconText` 节点经 `icon_text_v1` capability 声明，由共用 HUD 在模型窗口绘制，
  并复用设置窗口既有组件配置；图标槽高度固定、宽度由内容决定（位图按方形，文字徽标按自身宽度
  撑开，避免三字母语言缩写压到名称上）；未声明的新节点在进程边界拒绝。
  其余候选 Issue（#905、#74、#945、#927）保留。插件配置、状态与启用标记按环境原子持久化；更新
  替换 registry 的实际入口，失败恢复旧版本。边界、取舍与限制见 ADR-0090、ADR-0091、
  ADR-0092、ADR-0093、ADR-0094、ADR-0095、ADR-0096。
- 插件最近一次有效输出是内存配置与状态的单一来源。启用须完成握手、Start、语言协商与持久化后
  才发布 Enabled；显式安装（包括卸载后重装）成功后自动走该启用流程，仅更新已安装插件时保留禁用选择。
  自动启用失败保留已安装包，复用全局错误通知并允许手动重试启用。
  配置落盘失败停止进程并保留上次有效配置。正常配置／动作拒绝不破坏协议会话，
  传输、序号或声明能力的响应失败则隔离该插件。服务关闭入口并清理排队回复后停止全部进程，
  停止或持久化失败须向应用报告，不将强杀视为正常退出。

## 2. “纯 Rust”的定义

本项目中的“纯 Rust”定义为：

- 应用入口、UI、状态、动画、输入、配置、模型管理、窗口、渲染和系统服务的产品边界均由本
  Rust workspace 组装和拥有；实现可以使用经过评审的第三方 Rust crate。
- UI、运行时和平台服务均由同一个 Rust workspace 构建和管理，第三方依赖不得形成第二套业务
  runtime 或绕过既定 command/event/snapshot 边界。
- 允许通过窄 FFI 调用官方 Cubism Core 平台二进制，因为 `.moc3` 运行依赖厂商 SDK。
- 操作系统 API、GPU driver 和系统 framework 不属于应用语言范围。

因此对外准确表述应为“BongoCat 应用代码使用 Rust 重写”，而不是“最终二进制完全不含任何非 Rust 代码”。

## 3. 目标与非目标

### 3.1 目标

- 使用 Rust 实现完整的桌面应用、设置 UI 和实时运行链路。
- 使用一套 Rust 业务实现覆盖 Windows 和 macOS。
- 保持现有模型、动作、表情和用户资源格式尽可能兼容；配置使用全新的配置 schema 和命名。
- 修复输入事件丢失导致的永久卡键，包括 issue #47 的截图快捷键场景。
- 设置界面具备一致、清晰、可主题化的桌面体验。
- 模型窗口具备低延迟、透明、置顶、穿透、多显示器和高 DPI/Retina 支持。
- 所有后台服务具有明确的 start、stop、restart 和 shutdown 生命周期。
- 使用 fixture 验证跨平台行为，而不是只依靠人工观察。

### 3.2 非目标

- 首发不支持 Linux，不承诺 Wayland 全局输入能力。
- 不提供进程内插件 ABI。
- 不要求 Windows/macOS 像素完全一致。
- 不把 GPUI fork、Zed 私有 UI crate 或第三方输入库变成业务 API。
- 历史版本只作为行为与模型资源参考；BongoCat 不读取或导入旧 Tauri/Pinia 配置。
- 不在技术 spike 通过前完整迁移所有产品功能。

## 4. 设计原则

| 原则           | 设计约束                                                   |
| -------------- | ---------------------------------------------------------- |
| 单一状态所有者 | runtime 独占输入、动画、配置和模型可变状态                 |
| 实时链路内聚   | 输入直接进入 runtime，模型求值后生成不可变渲染快照         |
| 输入最终一致   | 按键边沿、系统状态校正和生命周期复位共同维护 pressed state |
| UI 与渲染分离  | GPUI 负责设置，独立 overlay renderer 负责 Live2D           |
| 平台能力显式   | 系统 API 封装在平台模块，业务 crate 不接触平台 handle      |
| 先复用后自研   | 依次评估现有代码、标准库、平台能力、已安装及成熟第三方方案，再写最小自有实现 |
| 配置可恢复     | v1 schema、环境隔离、验证、备份和原子提交均可测试          |
| 行为可重复     | fixture、规范化状态快照和平台 smoke test 共同验收          |

## 5. GPUI 决策

### 5.1 为什么选择 GPUI

GPUI 用于设置窗口、模型管理、快捷键编辑、权限状态、更新和诊断：

- Rust 原生、GPU 加速，适合视觉统一的桌面工具界面。
- Windows 后端使用 Win32、DirectWrite、D3D11/DirectComposition，macOS 使用 AppKit/Metal。
- retained/immediate 混合模型适合设置表单、列表、实时预览和自定义控件。
- 已有目标桌面平台 backend，并为后续 Linux 留出路径。
- Zed 的实际产品规模证明其能够支撑复杂桌面 UI。

### 5.2 GPUI 边界

GPUI 仍是 pre-1.0，公共渲染 API 也没有稳定的 Windows/macOS 外部 Live2D 纹理合成路径。因此：

- 正式 workspace 只直接依赖 crates.io 的 `gpui-kit = "=0.7.3"` 并提交 `Cargo.lock`；GPUI Kit
  是唯一直接 GPUI 依赖，其 suite 内五个 package 都从同一 registry 版本解析。禁止另行声明或替换
  `gpui`、platform、component 和 assets。
- v0.7.0 是首个同时发布 `SettingGroup::variant()` 与 `Popover::arrow()` 的 release，此前为拿到
  这两项能力而固定的 `longbridge/gpui-kit` git revision 已删除，`deny.toml` 不再放行该仓库。
  GPUI Kit 仍通过 crates.io 的 `gpui-pre 0.3.9` 同步包提供元数据对应 Zed `gpui 0.2.2` 的整套
  GPUI crate，并把这套家族精确 pin 在 `=0.3.9`。
- 不自动跟随 Zed main，不直接依赖 Zed 应用内部 UI crate。
- 以 `gpui_kit::component` 提供的主题和基础组件为 design system 基础；窗口使用其官方
  `Root`，图标使用 `gpui_kit::assets`，项目只保留领域适配、产品 token 覆盖和组件库未覆盖
  的薄业务控件。应用统一调用 `gpui_kit::init`，平台入口只从 `gpui_kit::platform` 获取。
- GPUI `Entity` 只保存视图状态；真实输入、动画、配置和模型状态由 runtime 管理。
- 正式 `bongocat-ui-protocol` 定义设置 command/snapshot 协议，`bongocat-ui` 只负责 GPUI 视图与
  presentation policy；`bongocat-app` 的有界 service worker 独占配置写入和 runtime command，
  UI executor 不执行阻塞 I/O。
- `SettingsSnapshot.revision` 是 UI 快照排序用的单调版本，能够因 runtime、平台状态、诊断或
  catalog 变化推进；可编辑配置另携带可选 `config_revision`，仅由当前环境的持久化配置版本
  驱动。修改配置的 command 必须携带 `expected_config_revision`，在任何 config/runtime 写入
  前执行 compare-and-swap，避免输入诊断等无关变化制造假冲突。
- `appearance.theme` 通过独立 `SettingsTheme` 投影和 revision-checked typed command 修改，由
  Application owner 原子持久化，不进入 runtime。GPUI 收到新 snapshot 后调用组件库公开的
  `Theme::change` 即时更新内容；选择在快照往返前先乐观应用（`system` 在 macOS 上先清应用级
  覆盖再解析，见 ADR-0048 修正）；`light`/`dark` 同时请求匹配的原生窗口外观，`system` 清除
  覆盖并仅在该模式下响应系统外观通知。Entity 只缓存已经应用的显示模式以避免重复刷新，不成为
  配置事实来源。
- **原生表面（窗口框、系统弹框、右键菜单、托盘菜单、文件选择框）的主题由 `bongocat-platform`
  的 theme 模块独占（ADR-0048）**，UI 层不再直接调用平台外观 API。该模块只接受**已解析**的
  `AppTheme`（`System` 不往下传），并按平台能力矩阵落地：macOS 用进程级
  `NSApplication.appearance`，一处覆盖窗口框、弹框、菜单和面板；Windows 用
  `DWMWA_USE_IMMERSIVE_DARK_MODE` 覆盖窗口框——该属性一旦显式写入便不再自动跟随系统，因此
  偏好为 `system` 时（平台层收到的是 `None`，`System` 不往下传）以 gpui 同源的
  `UISettings` 查询实时重推导并写入该属性；其余表面接受**跟随系统主题**，由进程在创建任何
  窗口前调用一次未文档化的 `SetPreferredAppMode(AllowDark)` 使其生效。`system` 的解析口径统一
  在平台层（macOS 查 `NSApplication.effectiveAppearance`）且全 UI crate 只有一处解析入口，
  render 路径与 smoke 断言共用它——不读 gpui 的窗口外观缓存，因为该缓存只在延迟触发的
  `appearance_changed` 中更新；也不复用 gpui 的外观名映射，因为它不识别
  `AccessibilityHighContrastDarkAqua`，会把开启「提高对比度」的暗色系统判成浅色。主题失败一律
  降级为该表面保持系统外观，不报错、不改配置、不阻止启动。
- `appearance.language` 只接受 `system`、`zh-CN`、`zh-TW`、`en-US`、`ar-SA`、`vi-VN`、`pt-BR`、`ko-KR`、`fr-FR` 和 `ru-RU` 十个当前 v1 值，默认 `system`。
  平台 adapter 在启动时读取系统首选 locale，并按 primary subtag 归类（RFC 4647 language-subtag
  fallback）：`ar`、`ar-EG`、`ar-SA` 等阿拉伯语 locale 归为 `ar-SA`，`vi` 与 `vi-VN` 归为 `vi-VN`，
  `pt` 与 `pt-PT` 归为 `pt-BR`，`ko` 归为 `ko-KR`，`fr`、`fr-CA` 等法语 locale 归为 `fr-FR`，
  `ru`、`ru-KZ` 等俄语 locale 归为 `ru-RU`，简繁之外的英语 locale 归为 `en-US`。`zh` 是
  primary subtag 唯一无法判定的情形：简繁是不同书写体系而非地区变体，因此 `zh-Hant` 与 `TW`/`HK`/`MO`
  归为 `zh-TW`，其余 `zh` 标签归为 `zh-CN`。
  其它 locale 也回退 `en-US`，不把解析结果写回配置。UI 通过独立 `SettingsLanguage`、revision-checked typed
  command 和 GPUI Kit `Select` 修改并立即刷新窗口标题、导航和当前可见文案。
  未知持久化值直接拒绝，不增加 alias、开发中间版本兼容或旧配置导入。
  语言下拉里每种语言用自身文字书写（endonym），因此看不懂当前窗口语言的用户仍能找回自己的。
- 启动项等系统能力通过 UI 自有的 typed platform snapshot 显示，由 settings service worker
  读取和显式变更；外部状态变化递增 settings revision。读取失败只形成可重试状态，写入失败
  不改变 config/runtime，Development macOS 的 unsupported 状态不允许发出变更 command。
- 输入诊断通过 UI 自有的计数型 snapshot 投影 captured/reconciled/fallback/reset、sequence 和可靠队列
  transport 指标；不得包含具体按键、原始事件或时间戳。即使 queue full 等 transport-only 变化
  未推进 runtime revision，settings service 也必须观察投影变化并推进 settings revision。
- 设置 UI 采用 visual-first 契约（ADR-0054）：项目只定义并绘制用户可见、可操作的内容。
  BongoCat 不维护项目自有 AccessKit tree、native bridge、辅助技术 action、隐藏 label/action
  或只为辅助技术存在的文案；`gpui-kit` 传递提供的默认语义不作为项目 UI contract。
- 可见控件、键盘导航、focus、loading/error 和 value 共用同一份 UI snapshot；实现和 smoke
  只为可见行为建立断言，不复制辅助语义状态。
- GPUI 不加载 Cubism、不持有模型 GPU 资源、不驱动模型帧循环。
- 全局快捷键使用配置边界编译出的 `CompiledShortcuts`，由操作系统注册（Windows
  `RegisterHotKey`、macOS `RegisterEventHotKey`，见 ADR-0044），单一 owner 线程持有平台
  manager 并把共享 `ShortcutTable` 增量映射为真实注册；只有匹配当前 active model 的
  motion/expression target 才能转成 typed runtime command。只有物理按下边沿才分发：
  两个平台都会在组合键被按住期间按系统重复节奏继续投递 pressed 事件，重复事件必须被丢弃
  而不是再次触发目标，因此一次按住永远只产生一次动作。应用级 target 必须经 coordinator 的
  配置 revision-aware
  command 执行，平台层不得直接改 overlay 或设置状态。配置提交后通过共享 `ShortcutTable`
  原子替换 compiled bindings，owner 线程在下一轮轮询读取新表；快捷键注册与输入服务生命周期
  解耦，替换不涉及输入管线的 pressed set。增量映射以 chord 为身份：仍留在表内的 chord 复用既有
  注册（平台会拒绝重复注册，或产生重复的注册），只把其 target 更新为新表的目标；离开表的 chord
  必须注销并从 owner 的记录中移除，否则同一组合键再次进入表时不会被重新注册。跨模型复用同一
  组合键是合法配置，模型切换正是靠这一步把共享 chord 从旧模型改指新模型，否则它们会被下游的
  active-model 判定当作非活动模型丢弃。应用级 target 通过有界
  typed handoff 进入 settings service；显隐、镜像、穿透、置顶以及三个模型输入忽略开关由唯一
  Application owner 按当前配置 revision 持久化，后三个 target 分别切换 `model.ignore_pointer`、
  `model.ignore_keyboard` 和 `model.ignore_gamepad`，不停止平台输入采集。`open_settings` 交给
  GPUI coordinator，避免平台线程直接触碰 UI 生命周期。`open_settings` 通过线程安全的一次性请求位
  交给 GPUI frame source，后者在
  owner 线程切换设置窗口可见性：窗口已显示时关闭并销毁，两个平台都走同一套 GPUI close 路径；
  窗口不存在时才创建并显示。设置窗口的当前侧边栏页面由 app coordinator 持有的 process-local
  `SettingsNavigationMemory` 记忆，重建窗口时恢复，应用重启后回到 Appearance。forwarder 必须支持
  有界停止与 join。
- 快捷键页面由两个带标题的 group 组成，每个 group 的第一行是它自己的门禁开关：`启用窗口与输入快捷键`
  （`shortcuts.commands_enabled`，默认 `true`）与 `启用动作和表情快捷键`
  （`shortcuts.model_behaviors_enabled`，默认 `false`）。两个门禁彼此独立，各自只决定对应的一半是否
  进入活动的 `CompiledShortcuts`：都不清空、不改写配置中的绑定，因此重新打开时无需重录即可恢复
  全部已校验绑定。门禁的唯一实现点是 `ShortcutConfig::active_bindings`——"此刻生效的绑定"的唯一
  投影，模型侧的活动模型过滤也在同一处，应用层与平台层不得再判一次。门禁变更必须经
  revision-checked settings command 原子持久化并替换共享 shortcut table。
  两个开关都是正向字段的直出：可见 UI 和 settings command 读同一个布尔值，全链路不存在取反；
  开关只带标题、不带描述（标题已经表达了它的作用），因此两个分组第一行都是纯标题行。
  门禁关闭时该作用域的行在 UI 上置灰且不可交互（捕获与清除都不再可用，tab 跳过），
  mutator 用同一谓词守卫；这是「开关门禁」统一禁用绑定规则（ADR-0053，并经 ADR-0054
  收窄为“可见行与 mutator 同源”）的落地。
- `shortcuts.model_behaviors_enabled` 默认关闭是对旧版行为的刻意收窄：旧版在模型加载完成后无条件为
  每个 motion 和 expression 自动分配一整层 `primary + [Shift/Alt] + 数字/字母` 组合键，用户没有
  拒绝的机会。BongoCat 按维护者决定移植这套自动分配，但把"是否让这些组合键真正生效"交给用户。
  该开关只作用于 motion/expression 绑定，不得清空或改写配置中的绑定，也不得连带禁用
  `open_settings`、overlay 显隐以及三个模型输入忽略开关等应用级快捷键——应用级快捷键有它自己的开关。
- `model.behavior_names` 是每个模型每个行为一行的自定义显示名，`behavior_id` 与快捷键绑定、随机播放
  勾选共用同一种拼法。设置窗口把它解析成 `SettingsModelBehaviorName`（只含已命名的行、只含当前模型），
  `shortcut_rows` 优先用它作为行标签，未命名的行保持「动作 N / 表情 N」。空白名字不落盘，清空字段等于
  删除这一行；删除模型时一并清掉它的名字。窗口侧的限长与配置侧一致
  （`MODEL_BEHAVIOR_NAME_MAXIMUM_CHARS`），因此窗口不会送出配置会拒绝的值。改名在行内完成（ADR-0085
  §4）：行名称后面有一个编辑图标（提示就是「重命名」一词，且是唯一入口），点击它把名称就地换成文本框；
  字段自身不带控件与说明文案——Enter 保存、Esc 放弃、焦点被别处拿走视为保存，字段仍是原标签时不发送
  请求。一次只有一个字段打开，打开另一行的编辑会先提交已打开的那份编辑。录制/播放/清除三个控件的位置与
  tab 序号保持不变，改名面不新增 tab stop。
- 动作和表情快捷键的自动分配与旧版同构：模型激活时（`prepare_model` / `select_model`）按声明顺序
  遍历该模型的 motion 与 expression，依次填入 `[primary]`、`[primary, Shift]`、`[primary, Alt]`、
  `[primary, Shift, Alt]` 四层、每层先数字后字母的组合键，共 144 个名额；`primary` 在 macOS 是
  Command、其它平台是 Control。编号对每个模型独立从第一个名额开始——占用范围是"应用级 command 绑定
  + 该模型自身的绑定"，其它模型已占用的组合键不计入，因为同一时刻只有当前模型的绑定生效。已有绑定
  的行为永不重写，因此重复激活是幂等的，只有用户尚未录制的行为会被补上；同一作用域内已被占用的组合键
  跳过而非重用，否则 `shortcuts.conflict` 会让整份配置失效。分配结果随选中模型同一次 commit 落盘，
  且不依赖 `shortcuts.model_behaviors_enabled`——绑定在快捷键页面始终可见，门禁关闭时该分组行置灰
  不可改（ADR-0053），是否进入平台匹配表则由同一分组第一行的 `启用动作和表情快捷键` 开关决定。
- 只有当前模型的绑定进入平台编译表。配置按模型保存绑定且跨模型允许复用同一组合键，所以
  `shortcuts.conflict` 是作用域内的判定（命令内唯一、同一模型内唯一、模型绑定不得与命令冲突），
  整份配置本身不是一张无歧义的表：`active_shortcuts` 先按当前模型投影再编译。`prepare_model` 与
  `select_model` 都在激活成功后重建该表，因此被离开的模型立即停止触发它独占的组合键，被切到的模型
  无需重启即可用自己的组合键，非活动模型的绑定也不再占用全局热键。
- `system.show_status_icon` 通过独立的 revision-checked settings command 修改。settings worker
  以有界 request/reply bridge 请求平台主线程隐藏或显示状态图标，平台成功后才由 Application owner
  原子提交配置；配置提交失败时必须把图标恢复为旧状态。macOS/Windows 共用 `tray-icon 0.26.1` 托盘
  owner 与直接依赖的 `muda 0.21.2` 菜单 owner：`TrayIcon`、一个 popup 菜单根、菜单项 receiver 和强类型
  事件队列在整个运行期保持存活，`set_visible` 只改变平台表示（macOS 移除 `NSStatusItem`，Windows 保留
  注册并设置隐藏），重新显示不创建第二套业务状态或菜单 owner。托盘和 overlay 右键复用同一棵菜单树，
  由 `muda` 从 overlay 的真实 HWND/`NSView` 弹出，不借用托盘隐藏窗口。
  正式启动不创建或显示设置窗口，设置窗口、单实例唤醒和 application reopen 仍提供恢复入口；
  平台失败只返回稳定匿名 settings error。
- `system.show_taskbar_icon` 只控制 Windows 模型窗口的任务栏按钮，默认 `false`，不改变窗口
  可见性，也不映射为 macOS Dock 图标。默认关闭是刻意的：模型窗口是无标题栏的 `WS_POPUP`，
  它在任务栏里的按钮没有用户可操作的对应窗口，而设置窗口才是可用的任务栏入口，因此默认
  不额外占用一个任务栏位置。设置窗口始终保留 GPUI 创建时带的任务栏按钮与原生标题栏：
  给它套上 `WS_EX_TOOLWINDOW` 会连标题栏一起换成工具窗口的短标题栏，因此产品不写它的
  扩展样式。该偏好在桌宠模式切换模型窗口的 `WS_EX_APPWINDOW`/`WS_EX_TOOLWINDOW`；普通窗口模式
  固定使用 `WS_EX_APPWINDOW`，以保留普通标题栏和可恢复的任务栏入口，原偏好不被重写。
  settings worker 通过独立的有界 request/reply bridge 请求主线程在 overlay 会话上应用并回读，
  平台成功后才由 Application owner 按 expected revision 原子提交；配置提交失败时恢复旧值。
  启动必须把当前 v1 值写进 overlay 会话选项，模型切换重建 HWND 时沿用会话记录的应用值，
  平台失败只返回稳定匿名 settings error。
- `system.show_dock_icon` 控制 macOS 仅剩猫窗口时是否显示程序坞图标，默认 `false`，
  独立于 Windows 的 `show_taskbar_icon`。设置或更新窗口打开期间（包括最小化）保持 `Regular`
  并显示 Dock 图标；全部关闭后按后台偏好使用 `Regular` 或 `Accessory`（ADR-0054）。
  Application 主线程复用 GPUI 的窗口列表计算实际模式，打开普通窗口前启用 Dock，关闭回调中
  重新计算；开窗失败恢复后台偏好。切换偏好不关闭、隐藏或重建已有窗口，不枚举 AppKit 窗口
  或自行恢复焦点。配置仍先在主线程应用实际模式并回读，再原子提交；配置失败恢复旧偏好，
  返回稳定匿名 settings error。启动应用后台偏好排在 overlay 初始化之后。
- macOS 顶部应用菜单由应用层使用 GPUI Kit 公开 API 安装（ADR-0098），菜单与窗口快捷键
  共用 action；`⌘W` 关闭当前产品窗口，`⌘Q` 通过已有保存与 shutdown 流程退出，`⌘,` 打开或
  聚焦设置。最小化、缩放和隐藏使用框架原生操作，编辑复用组件 action；菜单文案跟随产品语言。
- 关闭设置窗口不影响 runtime、输入、音频、frame source 和 overlay，它们继续由 app
  coordinator 持有。设置和更新窗口的普通 close 都销毁各自的 GPUI 窗口；设置窗口下次打开时创建新的
  `Entity`，更新窗口也按原有行为重新创建。两个平台共用 GPUI close 路径，平台差异不改变窗口生命周期。
  设置侧边栏当前页面由 app coordinator 持有的 process-local `SettingsNavigationMemory` 记录：
  `SettingPage::title_suffix` 在当前页渲染时回报页面，新的设置窗口用该 index 作为
  `Settings::default_selected_index`；应用重启后重新从 Appearance 开始。系统菜单的 presentation 轮询
  同样不得每秒重建完整快照：它先读取只返回 revision 的命令（`ReadSnapshotRevision`，只比较 service
  已持有的状态），仅在 revision 变化时才读取完整快照，完整快照中的模型目录扫描因此不再随 `20 Hz`
  轮询反复执行；`CGPreflightListenEventAccess` 这类 TCC 查询由 snapshot clock 按上限 `1 s` 缓存，
  只有显示用途的值不再要求每次快照都访问系统。Windows GPUI 0.2.2 的最终 `WM_DESTROY` 同步重入
  兼容退出路径仍只用于显式 Quit 后的产品 owner 关闭阶段；普通设置/更新窗口销毁必须由双平台原生
  smoke 验证。Windows 显式退出先请求 frame source 停止并停止输入生产者，确认 frame source 已退出后
  再 shutdown/join runtime、配置和音频 owner，最后释放 renderer/GPU 与 overlay；该兼容措施不得提前
  终止业务 shutdown；升级到修复此回调的固定 GPUI 版本后必须移除，并恢复正常 GPUI 析构门禁。
- 正式 executable 无参数启动时持续运行到显式 Quit 或系统终止；正数 `--run-seconds` 只用于
  有界 smoke/诊断，不能成为安装包或 Finder/Explorer 启动的隐式退出条件。所有正常退出仍须
  进入同一 shutdown coordinator。
- Windows 的 GPUI 平台循环独占线程消息派发；宿主产品调用的 overlay `tick` 不得再次 pump
  Win32 队列，并且必须在没有持有 GPUI `App`/`Window` borrow 时执行。独立 preview 的
  `run_for` 循环才负责主动 pump。这一约束防止 D3D11 tick 同步派发设置窗口消息后重入
  `AsyncApp`。
- 平台服务不返回 GPUI 类型，避免框架扩散到业务模块。
- GPUI 升级必须单独提交，附变更说明、双平台构建和 UI smoke test。

所有新的 crates.io 直接依赖同样先选择引入时最新的非 yanked 稳定版，再精确 pin 并提交 lockfile。只有 Rust toolchain、目标平台、许可证或已验证的安全边界不兼容时才允许暂缓，且必须留下可复核的版本差异和解除条件；不能用旧版本回避正常的 API 迁移。传递依赖在上游约束允许的范围内保持最新，不 fork 上游只为修改版本号。

Phase 0 必须验证输入法、文本编辑、缩放、UI/主题、窗口重开、托盘应用生命周期，以及 GPUI 设置窗口与独立 overlay 共存。ADR-0011 允许已通过自动化契约的模块进入正式 workspace；未解决的问题继续阻塞对应完整功能或 stable 发布，并必须在进入完整 UI 实现前解决并记录。

## 6. 总体架构

```text
                       GPUI settings window
                              |
                       Commands / Snapshots
                              |
                     App coordinator/service
                              |
Platform input ---> Runtime thread ---> Model/Animation state
     |                    |                    |
     |                    +--> Config service |
     |                    +--> Audio service  |
     |                                         v
     +--> reconciliation                 Render snapshot
                                                   |
                                      Native overlay window
                                      D3D11 / Metal renderer
```

### 6.1 模块责任

- `app`：应用入口、服务装配、生命周期、单实例和 shutdown coordinator。
- `runtime`：唯一业务状态所有者，处理输入、快捷键、动画选择和模型命令。
- `ui`：显示 runtime snapshot，发送显式 command，不直接修改业务字段。
- `platform`：窗口、输入、托盘、权限、显示器、启动项、文件和更新。
- `model`：模型包解析、路径安全、资源索引和只读预置模型目录；不持有用户 store 的写入生命周期。
- `model-store`：用户模型 store、writer lock、staging/提交/删除、目录与 BongoCatMver 导入、键名归一化和用户侧封面覆盖。
- `live2d-playback`：motion3/exp3 字节解析、曲线/fade/loop/UserData 与 expression 混合的纯数值求值；不持有 Cubism Core 或 GPU 资源。
- `live2d-render`：将 `CommittedModel` 的纹理、背景和键位图资源准备为 `RenderResources`，并提供同源的键位图清单与 overlay 解析；不持有 Cubism Core 或 GPU handle。
- `live2d`：Cubism Core 生命周期、Core parameter/part 写入、motion/expression 到 Core 的适配和不可变 `RenderSnapshot` 生产。
- `audio`：motion 音效的有序 command、FLAC 解码、唯一 voice、输出设备和 shutdown。
- `render`：不可变 render snapshot 和 renderer contract。
- `config`：环境隔离、当前 v1 schema、验证、备份和原子提交。

### 6.2 依赖方向

```text
ui protocol <------- app -------> runtime <------- platform adapters
                    |                 |
                    v                 v
             model-store ---------> model
                    ^                 |
                    |                 v
              user model data     live2d-render ---------> render contract
                                      ^                 ^
                                      |                 |
                                      +------ live2d ---+
                                      |
                                      +------ live2d-playback

                         D3D11 renderer / Metal renderer
```

业务 crate 不得导入 Win32、Objective-C、GPUI 或 GPU handle。平台实现可以依赖业务定义的 command/event 类型。runtime 可直接使用 `live2d-playback` 的 clip/evaluation 类型和 `live2d-render` 的键位图解析 contract；两层都不读取 runtime command、Core snapshot 或 GPU 资源。

## 7. 仓库布局

```text
BongoCat/
  Cargo.toml                  正式 workspace 根
  Cargo.lock
  rust-toolchain.toml
  resources/                  随产品打包的模型与产品图标
  crates/
    bongocat-app/             入口、装配和 shutdown
    bongocat-input/           平台无关输入协议、producer 和 latest-value transport
    bongocat-ui-protocol/     设置/更新 DTO、typed command、reply 和 bounded client
    bongocat-runtime/         状态、输入 reducer、模型投影、动画和命令
    bongocat-config/          schema、环境隔离和原子存储
    bongocat-storage/         用户私有存储原语：权限、私有目录、原子替换
    bongocat-model/           模型包解析、只读资源索引和预置模型目录
    bongocat-model-store/     用户模型持久化、导入事务、Mver 转换和封面覆盖
    bongocat-live2d/          Cubism Core 边界与 Core-coupled model adapter
    bongocat-live2d-playback/ motion3/exp3 纯解析、曲线求值和 expression 混合
    bongocat-live2d-render/  模型资源准备、键位图清单和 overlay 解析
    bongocat-audio/           motion 音效队列、解码与设备 owner
    bongocat-render/          render snapshot/contract
    bongocat-ui/              GPUI 设置界面和 design system
    bongocat-update/          发布清单读取、版本/target 判定、载荷验签与安装策略
    bongocat-platform/        Windows/macOS 平台服务
  shared/
    config/                   JSON 配置 schema、命名与存储契约
    behavior/                 输入、动画和快捷键规范
    fixtures/                 输入序列、预期状态和模型样本
    resources/                模型、图标和本地化
  tools/                      不随应用发布的验证与考古工具
  docs/
    adr/
    benchmark/
    migration/                历史参考，不进入生产配置路径
```

crate 是编译和责任边界，不是动态库。首期不为目录美观建立空 crate；只有依赖方向或测试隔离确实需要时才拆分。

`bongocat-ui-protocol` 只承载设置/更新服务的进程内强类型 contract：snapshot、command、reply、
operation control、state handle 和 bounded client/endpoint。它不依赖 GPUI、OS API、配置、平台、
本地化或 update 库；`bongocat-ui` 负责把这些 contract 映射为 GPUI view，app service 负责把
config/platform/update producer 映射为 protocol 类型。debounce、语言显示文案、更新窗口轮询节奏和
文件选择后的展示判断留在 UI/适配器，不进入跨层 contract。

正式 workspace 位于仓库根目录，是仓库中唯一的产品构建入口。重构前实现仅在远端
`pre-refactor-tauri` 分支中保留，当前工作树不包含其源码、资源或构建入口；`master` 承载当前代码，
不作为旧实现参考。该路径安排不改变 crate 边界或产品架构。

## 8. Runtime 与并发

### 8.1 状态所有权

单一 runtime 线程拥有 `AppState`、`InputState`、`AnimationState` 和当前模型控制状态。其他线程不能通过共享可变引用修改它们。`bongocat-input` 只拥有平台无关的事件协议、可靠输入 hand-off、latest-value transport 和匿名诊断；`InputState`、输入到模型的投影以及 worker/shutdown 生命周期仍由 `bongocat-runtime` 独占。

```text
Input producers ---- reliable edge queue -----+
UI commands -------- reliable command queue --+--> runtime tick
Cursor motion ------- latest-value slot -------+        |
Gamepad axes -------- latest-value slot -------+        +--> UI snapshot
                                                        +--> Render snapshot
```

- Key/button down/up、设备连接和 command 必须可靠、有序；溢出是可观测错误，不能静默丢弃。
- 可靠队列溢出时必须清空无法证明顺序的缓存，并在队首注入 `Reset`；原始失败 item 返回 producer，溢出、恢复和被清理 item 数量进入诊断 snapshot。
- 鼠标移动和摇杆轴可以合并为最新值，不能阻塞边沿事件。
- `input.mouse.force_move` 打开时，平台 adapter 不发布绝对光标位置，而是把设备报告的相对位移
  累加成一个位置再发布（`CursorMotionAccumulator`）：以前台应用捕获指针、把光标钉在一处时，
  绝对位置不再变化但设备仍在报告每次移动，按绝对位置跟随的模型会停住。累加器以绝对位置为种子，
  在第一个采样和 viewport 变化时重新对齐，并夹在该 viewport 内；开启与关闭、以及输入 Reset
  都清空累加值。累加在平台线程完成而不是 runtime：`CursorProducer` 是 latest-value 通道，跨两次
  发布之间的位移必须在发布前合并，否则被合并掉的采样会连同位移一起丢失。累加值仍走同一条
  latest-value 通道和同一套平滑，因此 runtime、renderer 和 `ModelSettings` 都不知道这个开关存在。
- runtime 在独立 latest-value 通道之后按可注入单调时钟平滑光标位置；以 60 FPS 为基准每帧
  保留 `0.75` 的剩余距离，并在逻辑坐标距离小于 `0.5` 时收敛到目标。首个样本和显示器
  viewport 变化直接对齐目标，避免跨显示器插值使用错误坐标系；renderer 只消费平滑后的参数。
- 手柄 axis latest-value 以 `{device_id, connection_generation, axis}` 为 key 并限制总 key 数；共享 runtime transport 为每个 device id 的每次连接分配单调 generation，平台将同一 connection 通过可靠 `GamepadConnected`/`GamepadDisconnected` 事件和 axis key 传递。断开只清理该 connection 的 pressed/axis，不重置其他输入；键鼠状态校正不扫描 gamepad pressed state。旧 generation 的迟到边沿和 axis 样本必须计数并拒绝。
- Runtime 在 latest-value 消费后统一应用 `GamepadAxisSettings` 的 stick/trigger dead-zone；gilrs
  adapter 关闭默认 jitter/dead-zone filter 和环境 mapping，只负责 fork mapping 后的完整范围值、
  trigger 连续值与无效值诊断，不把设备默认 dead-zone 写入共享协议。轴值随后以
  `ModelInputSnapshot` 的不可变字段投影给 renderer。
- 手柄六个轴按 `{device_id, connection_generation, axis}` 分别取最新样本，不先挑一个
  connection 再只投影它的六个值；多手柄同时连接时后动的那只在它动过的轴上立即生效，回中
  读到 0（ADR-0082，与重构前合并全部手柄的同名轴一致）。
- `CatParamStickShowLeftHand`/`CatParamStickShowRightHand` 是模型声明的摇杆可见性，由
  `apply_model_input` 写入：该侧摇杆偏离中心（死区之后）或摇杆键按下即为 1。同一个条件也
  让该侧 hand-down 落下，但只在模型声明了该参数时——把 ADR-0042 的「缺图不动爪」从按键图
  片推广到摇杆美术，使键盘/鼠标模型上的摇杆完全惰性。三个事实仍互相独立：`*Stick*Down` 只
  表示摇杆键，`CatParamStickL*`/`R*` 只表示位置（ADR-0082）。
- 手柄连接状态的事实来源只有 runtime 的 `InputState`：`RuntimeSnapshot::input` 的
  `connected_gamepad_count` 是上层唯一可读的形式（ADR-0071）。产品 frame source 每帧已经读取
  该 snapshot，因此在「无手柄 ↔ 至少一个手柄」跨帧变化时向 settings service 发送一次无载荷
  `GamepadConnectionChanged`；第一帧只建立基线，发送失败保留待发状态并在下帧重试。
  settings service 处理时重新读取 runtime 计数，重复、迟到与补发的通知因此落在同一结果上。
  它是产品行为，因此走 `Application::select_model` 的同一条路径（配置 revision-checked 提交、
  行为快捷键分配、失败回滚、`selected_model` 持久化与两阶段 commit），不新增第二条切换路径，
  也不在 platform callback、UI executor 或 GPUI Entity 内加载模型。
- 平台 input worker 通过独立 latest diagnostics producer 发布项目稳定计数；该通道不占用可靠
  command/input edge 队列，Windows service tick 与 macOS run-loop slice 都刷新 live snapshot。
  callback 原子计数、worker 恢复计数和 cursor latest 统计在平台 owner 内合并后进入
  `RuntimeSnapshot::platform_input`；停止输入时须先发布包含 `clean_shutdown` 的最终快照，再停止 runtime。
- 动画和延迟使用单调时钟 `Instant`，持久化时间才使用墙上时钟。
- Runtime 可接收 typed `Tick` command，在使用注入单调时钟的 contract/fixture 或受控
  coordinator 场景显式驱动一次评估；生产环境仍由 runtime worker 的定时等待负责周期 tick，
  UI 和平台 adapter 不直接调用 renderer。
- `overlay.maximum_fps` 是 `15..=240` 的 runtime-owned 强类型设置，通过 revision-checked settings
  command 持久化并进入 `RuntimeSnapshot`。它同时决定 runtime 周期评估、GPUI owner 调度的产品
  overlay frame source 和独立 overlay run loop 的下一帧间隔；变更无需重启。间隔是相对**帧截止
  时间**的等待，不是帧完成后的延时：一帧的开销由等待吸收，因此只要单帧工作在间隔内完成，实际
  节拍就等于设置值——按「完成后起算」会让实际节拍变成 `interval + work`，设置越高偏差越大。
  命令驱动的求值可以提前于截止时间出帧以压低输入延迟，这种帧不消耗周期槽位，因此周期节拍不变，
  被呈现的帧率仍由 frame source 自己的节拍决定。renderer 仍只消费
  不可变 `RenderSnapshot`，不读取 config 或 GPUI 状态。overlay 隐藏时，runtime 周期等待和产品
  frame source 统一降至 `100 ms`；可靠 command 仍会立即唤醒 runtime，产品重新显示的轮询延迟
  上限为 `100 ms`。
- `motion_start` 触发的动作只播放一个循环：到达 clip 声明时长后，动作进入 completed 状态并
  保留该次完整求值产生的最终参数、part opacity 与 model opacity，作为当前 motion layer 在后续
  每帧默认值恢复后继续重放；它不会继续推进，也不会自动退回 idle。这里的“最终样本”包含
  model3/curve 自然 fade 的权重，完成语义不会绕过自然淡出而暴露更早的原始曲线端点。clip 的
  `Meta.Loop` 不改变这一点（它描述资源如何制作，不描述产品如何触发），否则动作会永远停在循环中。
  completion 由注入单调时钟和 clip duration 推导，不依赖下一帧是否已投递，因此 overlay 隐藏、
  睡眠或大时间步之后的命令不会仍把动作误判为 in-flight。completed motion 不再占用 priority
  保留位，下一次请求可替换或重新播放它；显式 `motion_stop` 仍可让最终姿态按资源 fade 退出。
  同一动作在同一 priority 上仍在播放时，重复请求被忽略（R5 motion queue 的 equal-priority
  规则），因此按键重复和连按既不会重启 clip 也不会重放 motion 音效。预览播放同样只播放一个
  循环并保持最终姿态，但每次请求都重新开始。显式停止的非零 fade 即使在 overlay 隐藏、没有
  下一帧时，也会按注入单调时钟在 fade duration 结束后视为 settled，避免过期 motion 阻塞随机行为。
- `model.allow_motion_overlap` 默认关闭，旧 v1 文档缺少字段时按 `false` 读取。
  打开后不同 motion identity 独立保留 clip、单调开始时间、完成状态、stop fade 与 UserData 游标；
  共享参数按接纳启动的先后顺序求值，后启动层用资源自己的淡入淡出权重覆盖前层；重播匹配
  identity 会移到末尾，幂等重复和 stop 不改变顺序。顺序来自插入次序而不是时间戳，因此同一
  时钟采样内的启动也有确定次序，旧层终态不会永久遮住其他动作组的新播放。
  优先级只仲裁匹配 identity，重复产品触发保持幂等，预览只重启匹配层。
  关闭开关立即只保留最近启动的存活层；成功模型 commit 和 shutdown 清除全部层。
  snapshot 的 `active_motions` 显示完整集合，`active_motion` 派生为最近启动的存活层；
  UserData 保留来源 identity。随机动作仍让位于任何未结束的手动动作，音效沿用单路有序
  worker（ADR-0088）。
- `motion_stop` 只作用于匹配的当前动作，包括已完成并保持最终姿态的 motion。非零
  `FadeOutTime` 在 runtime snapshot 中保留
  active identity 和首次 stop command sequence，renderer 以正弦权重淡出并在结束帧后
  清理；重复 stop 不重启计时，零时长立即清理。不同 motion identity 的旧 stop 不影响新动作；
  同一 ID 重播后仍是当前 run，之后到达的同名 stop 有意停止该 run。
- `model.random_behavior.mode` 不为 `off` 时，runtime 以可注入单调时钟按
  `model.random_behavior.interval_seconds` 从当前模型声明的对应类别列表中均匀选择
  一个行为（每个声明项等权）。mode 先收窄候选集合再抽取，因此选中项一定属于用户允许的类别；
  模型没有声明所选类别的行为时保持无操作，不退回另一类。第一次选择等待一个完整间隔；成功模型切换、
  设置变更和重新启用都会重锚定时器，长暂停只产生一次选择而不追赶补发。自动 motion 使用 `Idle`
  priority，不能替换正在进行
  的 `Normal`/`Force` 产品 motion；随机 expression 继续遵守最新 expression 替换语义，模型没有行为
  时保持无操作。待处理模型 commit 或 shutdown 时不选择新行为；自动行为与 shutdown request
  通过同一 admission gate 排序。shutdown request 只记录状态并立即开始有界等待，已被接纳的动作
  会在 worker 进入 shutdown drain 前完成，后续请求不会插入新的自动副作用。自动行为的 runtime
  event sequence 与 audio command sequence 分离，所有生产 audio command 使用
  `MotionAudioClient` 的独立序号分配器，并在同一 publish lock 下完成分配与入队。随机选择器使用
  runtime 内部 seed，测试可以通过固定 seed 和单调时间得到同一序列。
- 用户主动触发的 expression command 除了更新当前 `active_expression`，还写入 runtime snapshot 的
  `user_expression_memory`：该次选择时的模型身份、表情名与 command sequence。随机行为走
  renderer 而不是 command 队列，因此不会产生这条记录。
- `model.toggle_repeated_expression` 打开时，`SetExpression` 请求的表达式等于当前
  `active_expression` 时该命令变成「关闭」而不是「重新应用」：runtime 让所有表达式图层开始淡出、
  不压入新图层，`active_expression` 置空，并且**不**写 `user_expression_memory`。关闭动作因此不会
  进入 `model.last_expressions`，记住的仍然是用户最后选择穿上的那张脸。判定放在 runtime 而不是
  Application，因为两个触发源（设置窗口的播放按钮与快捷键）都收敛为这一条 command，只有 runtime
  知道当前生效的是哪个表情；模型切换会先清空 `active_expression`，被延迟到 commit 之后执行的
  「恢复上次表情」因此永远不会被读成重复触发。该记录描述「用户选过什么」而不是
  「屏幕上是什么」，所以它不随模型切换清除——切换会清掉 `active_expression`，而做出这次选择的
  模型仍需要把记录写进配置。Application 按模型身份把它并入
  `model.last_expressions`；模型成为当前模型时，若 `model.remember_last_expression` 打开且该模型
  有记录，Application 发送一次 `SetExpression`，runtime 在该模型 commit 后应用。记录只由
  `SetExpression` 产生，因此它是「用户主动」的唯一判据，不需要额外的来源标记。
- render snapshot 不含锁和平台对象，通过双缓冲或 latest-value channel 交给渲染线程。
- `ModelSettings` 是 runtime 的强类型模型交互设置：`mirror` 只影响不可变
  `RenderSnapshot::mirror_horizontal` 的水平变换，`mirror_pointer_tracking_horizontal` 只反转
  指针的 X/Z 产品参数，`mirror_pointer_tracking_vertical` 只反转指针的 Y 产品参数；两者相互独立，
  都默认 `false`。`ignore_pointer` 跳过所有指针参数覆盖；`ignore_keyboard` 和
  `ignore_gamepad` 只在模型输入投影中屏蔽对应来源的按键/按钮/手柄轴贡献，不停止可靠采集、
  pressed-state 恢复、诊断或快捷键注册。六项通过 `SetModelSettings` command 和
  revisioned snapshot 传播，renderer 不读取配置；三个输入门禁还可由对应的 application
  shortcut target 经 settings service 切换，持久化后仍只改变模型输入投影。
- GPUI 通过 command/snapshot 边界交互，不直接持有 runtime mutex。
- GPUI 拥有平台主事件循环；应用 coordinator 在该主线程调度 overlay `tick`，GPUI
  `Entity` 不持有 renderer、render snapshot 或 frame-loop 状态。
- shutdown 顺序：阻止新的 frame tick -> 停止输入 -> 确认 frame source 已退出 -> runtime
  drain/停止 -> 保存配置 -> 停止音频并 join -> 释放 renderer/GPU -> 销毁 overlay -> 关闭 GPUI。

### 8.2 输入事件

```rust
enum InputEvent {
    KeyDown { key: PhysicalKey, at: Instant, repeat: bool },
    KeyUp { key: PhysicalKey, at: Instant },
    MouseDown { button: MouseButton, at: Instant },
    MouseUp { button: MouseButton, at: Instant },
    CursorMoved { position: PhysicalPoint, at: Instant },
    DeviceConnected { id: DeviceId, at: Instant },
    DeviceDisconnected { id: DeviceId, at: Instant },
    Reset { reason: InputResetReason, at: Instant },
}
```

应用优先保存物理键身份；字符、布局和显示名称属于映射层。左右 Ctrl/Alt/Shift/Meta 必须可区分。

## 9. 输入可靠性

### 9.1 issue #47

PixPin、Win+L 或其他系统级快捷键可能让应用收到按下边沿，却收不到对应的释放边沿。输入系统不能把事件流视为永远完整，必须通过系统状态查询和生命周期复位保证 pressed state 最终一致。系统查询集中在输入服务中，renderer 不直接读取键盘状态。

### 9.2 Windows

1. 使用 `windows-rs` 调用 `RegisterRawInputDevices`，后台窗口接收 `WM_INPUT`。
2. 从 scan code、extended flag 和 `RI_KEY_BREAK` 建立物理键边沿。
3. runtime 维护 pressed set，但事件流不是唯一事实来源。
4. 校正使用单调时钟周期调度；默认每 `250 ms` 查询一次，并要求同一个 key 连续 `2` 次快照缺失才确认释放，避免单次系统查询异常误清除。时钟回退不得推进调度游标。
5. 对 pressed set 中确认释放的键生成内部 `KeyUp`。
6. 会话锁定、桌面切换、睡眠、设备移除、服务重启和队列异常时发送 `Reset`；这些生命周期复位不等待确认阈值。
7. 必要时用 `WH_KEYBOARD_LL` 补充合成事件，但 hook 不得覆盖 Raw Input 物理状态。
8. `RegisterHotKey` 只处理应用快捷键；冲突必须反馈 UI 并保留旧绑定。
9. 手柄由 `ayangweb/gilrs` 固定 commit 的 WGI backend 提供。adapter 将位置名、连接/断开和按钮
   送入可靠序列，将 stick/trigger 送入带 connection generation 的 latest-values；每 tick 最多
   drain 256 个 event，产品最多活动 4 个手柄。gilrs 默认 dead-zone、force feedback 和环境 mapping
   关闭，D-pad 使用 gilrs 自带转换；backend 构造失败只禁用手柄并计数，不能停止键鼠服务。Windows
   WGI 的 bounded join/错误 acknowledgement、hidden/unfocused Raw Input window 与 click-through
   overlay 下的实机投递仍是发布门禁；初始 held-state snapshot 也必须由 backend 提供。

Windows 的 `WM_QUERYENDSESSION` 与已确认的 `WM_ENDSESSION` 只记录系统终止请求并立即返回；
GPUI owner 在下一帧进入既有 shutdown coordinator，Win32 callback 不阻塞或析构 runtime/GPU 资源。

该方案不承诺安全桌面交付每个释放事件，而是保证丢事件不会产生永久卡键。
清除一个已按下 control 的路径是且只有三条：可靠 `KeyUp`、系统状态校正和生命周期 `Reset`。
经过的时间不构成释放：用户仍按住的按键与丢失的松开事件在时长上无法区分，用时长区分会把一帧
变慢变成一个猫不再相信的按键。因此没有按键释放超时配置，runtime 也不维护基于单调时钟的按键
期限或与之相关的匿名计数。

Windows 验收覆盖 PixPin `Ctrl+Alt+A`、Win+L、PrintScreen、UAC、管理员/非管理员进程、睡眠唤醒、多键连按和队列压力。

### 9.3 macOS

- 使用 listen-only `CGEventTap`，不经过 GPUI 响应链。
- 区分 Input Monitoring 的 unknown、denied、granted、restart-required 状态。
- 全局输入监听只请求 Input Monitoring：`CGPreflightListenEventAccess` 只读查询，权限请求只由用户
  发起的明确设置操作触发。设置窗口不安装项目 AccessKit bridge，也不需要、不得请求 Accessibility
  trust；Input Monitoring 状态与输入服务运行状态分别投影，授权变化不等于 tap 已重启（ADR-0024）。
  可见 settings 窗口最多每秒一次读取只读 preflight 并通过 revisioned snapshot 刷新该状态；轮询不发起
  TCC request、不重试或重启 event tap，窗口释放后停止。
- `PlatformInputDiagnostics` 以稳定 `service_status` 和单调 `service_start_attempts` 公开输入服务
  的 not-started/running/permission-denied/backend-unavailable/failed/stopped 状态，不携带平台错误文本。
  平台 owner 每次产品启动只尝试一次；权限拒绝或 backend 启动失败不阻止 overlay/runtime，settings
  health 进入 degraded 并以匿名状态进入 revisioned snapshot，不在后台循环请求权限或重启服务。
- 设置窗口只展示用户可操作的设置，导航分两级（ADR-0066）。一级页面按用户任务固定为
  Appearance & language、Model library、Model behavior、Model window、Input & interaction、
  Shortcuts、App & system 七个业务分类，About 作为设置菜单中的最后一个普通页面。Appearance & language
  直接展示主题与语言，不再重复同名分组；Model library 单独展示模型卡片，Model behavior 单独展示模型镜像、动作音效，以及随机播放内容的模式下拉（关闭 / 仅表情 / 仅动作 / 表情和动作，ADR-0072）和它控制的间隔，动作和表情快捷键仍留在 Shortcuts；Input & interaction 按 Mouse、Keyboard、
  Gamepad 分组；Gamepad 分组末尾是「连接或断开手柄时自动切换模型」门禁开关及其
  连接/断开两个模型下拉（ADR-0071）；App & system 按 Startup & desktop、Updates、Logging 分组。Updates、Logging 与 Model window 的设置项只保留标题和控件，
  不显示重复描述。Model window 继续按 Window behavior、Window appearance、Window performance 分组；
  「按住修饰键进行交互」的录入控件是 Window behavior 分组的**最后一行**（ADR-0080）。它排最后不是随意的：
  这一行是对另外两行的修饰而不是它们之中的一行，而任何线性位置都无法让它同时挨着那两行——鼠标穿透在
  第三行、鼠标悬停时隐藏在第六行，中间还隔着「保持在屏幕内」。放在整组之后，它读作对上方设置的一条附注；
  撤销型修饰出现在被修饰项之后，而不是之前（之前会读成「这个开关启用了它们」）。这一行是 Model window 页
  唯一带描述的设置项，符合 ADR-0066「描述只在标题与控件说不清时出现」：描述逐字写出被暂停的两项设置在页面上的
  标题且与页面顺序一致（先「鼠标穿透」，后「鼠标悬停时隐藏」）；控件只显示已录入的键，标题也只说明
  键的用途，没有说明它影响哪两项、以及松开会不会有事。描述同时承担邻接可能引起的误读——它就在行内，
  紧贴着它**不**影响的那几行。该描述同时进入搜索索引，因此在任意页面搜索「穿透」
  或「click-through」都能找到这一行。该行不跟随任何
  开关门禁，因为它同时被「鼠标穿透」与「鼠标悬停时隐藏」两个开关绑定，而门禁规则绑定的是「一个开关与其下方
  的设置项」；该行只在结构性编辑阻塞时禁用，取值保留到任一开关打开时生效。About 的
  操作行使用标准设置项：产品信息/手动检查更新、隐私安全的软件信息复制、项目主页、问题反馈和打开
  application-owned 日志目录；日志路径不进入 SettingsSnapshot，由 settings service 持有并校验。
  软件信息复制写入的是一个 JSON 对象而不是本地化文案：字段名稳定，不随界面语言变化，报告方可以检索、
  比较和引用。字段只包含 build 与进程事实——产品版本、build environment、Cubism Core 版本、平台与
  架构、操作系统版本与 build（由 `bongocat-platform` 在复制时向系统查询，因此不会像 revisioned
  snapshot 里的值一样过期）、界面语言、runtime health 与最近一次 render error code、input service
  状态、平台输入能力名与其是否具备（`input_capability` + `input_capability_available`）、已连接
  手柄数、input release 校正计数、当前模型来源与导入模型的就绪/无效计数（只计数与固定词表，不含
  模型 id、标题或目录）、设置窗口的显示缩放与逻辑尺寸（复制当刻从 `Window` 读取，因此布局问题
  可以被复现）；不含任何路径、模型名、日志正文、快捷键或用户配置值。系统无法自报版本时该字段
  缺省而不是填占位值。
  输入能力不是一个跨平台同形的 granted/denied/unsupported：macOS 门在 TCC Input Monitoring，
  Windows 门在提权令牌（`TokenElevation`，高完整性前台窗口存在时 Raw Input 才会继续送达，
  ADR-0032），因此契约用「平台自己的能力名 + 本进程是否具备」表达，两平台都真、都有用。
  早期实现用 macOS 语汇的 `input_monitoring_permission`，在 Windows 上报 `unsupported`，
  读起来像「该平台没有权限概念」而实际是「门在提权上且当前未提权」，已随本字段改为能力模型。
  仍未采集的是 GPU adapter 名称与渲染后端：它需要 Metal/DXGI 枚举（新的 `objc2-metal` 依赖或新的
  `windows` feature）与无法在本机验证的 unsafe FFI，不属于本字段的最小闭环；渲染问题先靠
  `runtime_error_code` 与 `cubism_core_version` 定位，adapter 名称是下一个独立条目。
  About 的描述只在标题和按钮说不清时才出现：产品信息行显示产品版本，不带 build environment
  （Development/Production 是同一份二进制、不同数据根，只对更新通道有意义，该值仍留在 snapshot
  与复制的软件信息报告里），软件信息行说明复制内容；项目主页、问题反馈与日志目录三行都不显示
  描述（标题与按钮已经说清各自做什么）。About 的操作按钮
  以「检查更新」为唯一实心 `primary`，「反馈问题」用 `danger` 描边，复制、项目主页与日志目录三行
  保持组件库默认按钮，使颜色本身始终携带含义。
  About 不再展示法律与隐私正文。页面与分组标题同时作为设置搜索关键词，
  旧页面名保留为只搜索的别名；模型库还索引当前模型显示名。About 位于同一菜单的最后一项。
  配置损坏在 settings window 出现前完成 fallback，不显示配置恢复横幅、按钮或重启提示。
  原 Diagnostics 页面已移除，输入可靠性计数、runtime/renderer 状态和 build 标识只留在
  app-owned 日志和匿名 diagnostics export 里：周期性刷新只服务于界面上仍在显示的数字。
  `OpenConfigBackupLocation` 与 `ExportDiagnostics` 仍是 settings service 的强类型排障
  command，不从常规 UI 触发；About 的日志动作只打开应用自有目录，不暴露诊断内容。Development、Production
  和 smoke 的设置窗口使用同一套可见页面、分组和按钮组成；smoke 只改变驱动方式，不额外显示“重置偏好设置”等产品窗口没有的控件。
- 产品启动时以只读 `CGPreflightListenEventAccess` 检查 Input Monitoring，缺失时用原生系统弹框
  引导用户。检查非阻塞：主线程完成窗口、菜单栏等正常初始化后，由专用 worker 线程执行检查与提示，
  提示未应答或被关闭不影响任何产品窗口的显示与使用（ADR-0032「非阻塞执行修正」）。提示不写配置、
  不写 window state、不缓存「稍后」，每次启动重新读取平台真实状态；提示本身不调用 TCC request
  （ADR-0032）。实现必须使用 `rfd` 无父窗口的**异步**消息框：同步路径会在调用线程上构造
  `PolicyManager`/`FocusManager` 并触碰共享 `NSApplication`，而 `gpui_macos` 的 `MacPlatform::run`
  需要该实例是自带 `platform` ivar 的 `GPUIApplication` 子类（ADR-0032「macOS 弹框实现修正」）。
- macOS 的「授权/去设置」动作在 ADR-0078 之后是 `permission-flow` 的 `INPUT_MONITORING` 引导
  面板：它把用户送到「系统设置 → 隐私与安全性 → 输入监控」并显示拖拽授权引导。该动作前先执行
  `tccutil reset ListenEvent com.ayangweb.bongo-cat`，因此每次进入流程都从「未授权」开始。面板的
  语言跟随产品语言（`CFBundleLocalizations` + 本应用域的 `AppleLanguages`），拖拽目标取自当前
  可执行文件所在的 bundle。`permission-flow` 的 Swift 静态库带来两项构建前提：链接它的每个包都要
  在自己的 build script 里加 Swift 运行时 rpath，打包要把 `PermissionFlow_PermissionFlow.bundle`
  放进 `Contents/Resources`。以上细节与未完成项见 ADR-0078。
- 监听 tap 被系统禁用、超时和 session 变化，并自动重建。
- listen-only tap 必须创建在 `kCGHIDEventTap` 的 `kCGHeadInsertEventTap` 位置（与 rdev 的 listen 一致），不得使用 session 层 tail append。实测 macOS 26.5.2：session tail 位置收不到右 Shift 的释放 `FlagsChanged`，且重复按下事件 flags 逐字节相同；同一台机器的 HID head 位置能收到全部修饰键的完整 press/release 对。tap 是 listen-only，只观察不修改、不吞事件；HID 层事件流跨用户会话可见，锁屏/快速用户切换仍依赖既有 session 生命周期 Reset 清空 pressed state。
- `FlagsChanged` 的 down/up 方向必须在 callback 中冻结，按优先级依次使用：事件 flags 相对上一个 `FlagsChanged` 事件的**设备位**跳变（flags 低 8 位中每个物理修饰键有独立 bit，左右天然区分，同侧兄弟键按住时家族 flag 不清零也不影响）、家族 flag 位跳变（rdev `LAST_FLAGS` 同思路）、按 callback 记录的前一边沿交替。HID head tap 下设备位跳变覆盖全部常规修饰键事件；session tail 上观察到的右 Shift 事件缺失/不变序列由交替回退兜底。decoder 状态不属于 runtime pressed state，并随任何 `Reset` 清空，周期校正强制释放候选时必须同步清除 decoder 记录。不得等到 consumer drain 时用较新的全局状态反推旧事件，无法识别的修饰键必须触发可观测 `Reset`。
- CapsLock 是唯一例外，必须单独处理而不是纳入上述交替规则。实测 macOS 27.0 arm64、同机 listen-only `kCGHIDEventTap` head tap：**N 次物理点按恰好投递 N 个 `FlagsChanged`，物理松开不投递任何事件**。`AlphaShift` 位是驱动在按下时翻转的**锁存**位，不是物理边沿；Apple 的无状态 Caps Lock 掩码 `NX_ALPHASHIFT_STATELESS_MASK (0x01000000)` 与 `NX_DEVICE_ALPHASHIFT_STATELESS_MASK (0x00000080)` 在事件 flags 中始终为 0。锁存键没有 `kCGEventKeyUp`，因此该键的物理释放**在平台层不可表达**，任何解码都无法恢复。平台按产品既定的「短暂触发」语义处理：`FlagsChanged` 到达即成为按下候选，候选存活 `100 ms` 后由 adapter 合成唯一的释放边沿，并通过 `set_pressed(57, false)` 重新锚定 decoder，使下一次点按重新解码为按下。该 `100 ms` 是 Caps Lock 行为的一部分，**不是可配置项**，也**不是**已移除的 `input.keyboard.release_fallback_timeout_ms`：后者要回答「用户是否仍按着」这个真实释放问题，本键没有可保留的按压状态。其余修饰键一律不得纳入该定时释放。
- 对键盘和鼠标 pressed set 分别使用 `CGEventSourceKeyState`、`CGEventSourceButtonState` 校正；右侧修饰键键码（54/60/61/62）在按住时也返回 false，必须同时查询其家族主键码（55/56/58/59）作为状态来源；保留 0–31 号 mouse button 身份，按统一的 `250 ms`/连续 `2` 次缺失策略确认释放，睡眠、锁屏、权限变化和 tap 重启时直接复位。CapsLock 的 `CGEventSourceKeyState(CombinedSessionState, 57)` 返回的是**锁存**状态而非物理键状态，因此周期校正无法代替该键自己的释放边沿；这正是 CapsLock 必须在 adapter 内单独定时的原因。
- 手柄由 `ayangweb/gilrs` 固定 commit 的 IOHID backend 提供；不再由 BongoCat 枚举
  `GCExtendedGamepad` 或管理 GameController background policy。连接分配新的项目 generation，按钮/
  连接边沿进入可靠队列，axis 进入固定容量 keyed latest-values；全局 Reset 后以相同 connection
  重播 gilrs 已缓存的 current held state，断开后的旧 generation 不得作用于重连设备。backend
  必须另外提供 authoritative initial snapshot、reset epoch 和 lossless release 证明后，才能把
  held-state/replay contract 视为完成。当前 runtime 不对 gamepad 做键盘式 reconcile；若 backend
  release 丢失，必须由 fork 提供 authoritative snapshot 或 health-triggered Reset。
- callback 只做映射和入队，不执行模型、文件或 UI 工作。

## 10. 平台实现

### 10.1 Windows

- 应用：GPUI/Win32 主事件循环，单实例使用 named mutex + 唤醒消息。
- Overlay：透明桌宠用 Win32 无边框 popup，普通窗口使用系统标题栏与 resize 边框（ADR-0089）。
  无已保存 bounds 时以 `350px` 作为 `100%` 的默认逻辑宽度，再应用当前 DPI 与缩放；高度按
  Cubism Core 返回的模型 Canvas 宽高比推导。恢复保存位置时保留客户区宽度并校正高度。
  只有呈现模式切换重建窗口资源；桌宠模式切换模型仍重建窗口，普通窗口切换模型保留 HWND。
  scale/opacity、圆角和屏幕约束设置在现有窗口上更新。桌宠非 click-through 模式的
  客户区支持拖动，click-through 仍返回 `HTTRANSPARENT`。桌宠右键拖动缩放窗口：位移越过
  `3px` 后按 `(dx + dy) * 0.5` 改 `overlay.scale_percent`（钳制在 `25–400`），窗口左上角
  不动，尺寸逐帧经 `IDXGISwapChain1::ResizeBuffers` 与就地重建的 render target、staging
  纹理、mask target 生效（不重建窗口、不重载模型纹理），松手后缩放写回配置（ADR-0057）。
  `keep_inside_screen` 开启时，窗口必须完整落在所有显示器矩形（`EnumDisplayMonitors` +
  `MONITORINFO.rcMonitor`）的并集内，因此允许覆盖任务栏，负坐标保持有效；跨显示器摆放只要不越过
  桌面边界就不纠正。创建、缩放/资源设置重建和模型重建立即收敛一个不可用的放置（窗口大于显示器时保留
  尺寸并把原点贴到显示器原点）；拖动后的收敛由 frame tick 驱动的延迟约束完成：窗口静止累计 1 秒后
  才移回显示器内，期间任何被观测到的位移都重新计时，因此跨显示器拖拽不会被打断。约束缓存最多
  `500ms` 复用一次放置检查，显示器变化（含拔掉外接屏）在静止窗口下也会被重新评估并纠正。关闭时
  不执行该收敛，但完全离开现存显示器的持久化 bounds 仍按 state 恢复规则回退。
  `always_on_top` 不是一次性的 `SetWindowPos`：topmost 波段成员资格由 user32 维护，而
  `SetWindowPos` 明确规定「topmost 窗口被排到任何非 topmost 窗口之后即不再是 topmost」，且该
  转换没有任何通知。因此窗口在创建/配置变化时进入波段后，`show` 与每帧 tick 都会校验
  `WS_EX_TOPMOST` 位及其与前台 topmost 窗口的实际 Z 顺序；丢失成员资格或前台窗口排到模型之前时，
  以 `SWP_NOACTIVATE|SWP_NOMOVE|SWP_NOSIZE` 重新断言（ADR-0096）。普通前台窗口只需读取样式，
  topmost 前台窗口通过同步 `EnumWindows` 检查顺序，不逐帧无条件抬升，也不压过本来就在模型上方的
  菜单或提示。不移动、不缩放、不抢焦点，也不与用户已关闭的开关对抗（开关值随窗口状态
  记录，tick 读同一份）。启用窗口跟随（`overlay.window_tracking`，ADR-0101）并锁定可见目标时，
  由跟随逻辑临时接管层级：仅在 `GW_HWNDPREV` 处于同一波段时插在其后，普通层最顶目标使用
  `HWND_NOTOPMOST`，避免错误升入 topmost 波段；此期间暂停 ADR-0096 守卫和 `always_on_top`
  即时应用，窗口重建后立即重放跟随层级，退出跟随后恢复 `options.always_on_top`。偏移量与缩放
  基准均按目标窗口有效 DPI 归一化到 96-DPI 逻辑像素，避免跨混合 DPI 显示器或 DPR 变化时漂移
  或双重缩放。独占全屏（exclusive fullscreen）应用会接管显示输出，任何普通窗口都无法
  覆盖，这是 Windows 的限制，不属于该守卫的范围。
- Renderer：D3D11 + DXGI；桌宠使用 DirectComposition/DWM 与预乘 alpha，普通窗口使用
  不透明 HWND blt swap chain，同时支持 OBS BitBlt 与 Windows Graphics Capture。
- DPI：Per-Monitor-V2，处理 `WM_DPICHANGED`、显示器热插拔和负坐标。
- 输入：Raw Input、状态校正、可选低级 hook、gilrs/WGI 手柄。
- 产品图标：`bongocat-app` 在构建期把 BongoCat 自有 `.ico` 编译进 Windows executable，用于窗口、
  任务栏和文件身份；它不再是托盘图标来源，托盘也不会回退到系统通用应用图标。
- 托盘：`tray-icon 0.26.1` 拥有 `TrayIcon` 和固定 GUID，直接依赖的 `muda 0.21.2` 为托盘和
  overlay 右键分别维护独立的 popup 根（避免跨菜单共享原生项实例，也避免托盘暴露未刷新的动态
  窗口跟随列表）。Windows 状态图标从 BongoCat 自有 `resources/icons/tray-windows.png` 解码；
  托盘隐藏点击恢复和 overlay 右键入口均由该唯一菜单 owner 管理，overlay 弹出使用自身 HWND，
  不借用托盘隐藏窗口。托盘菜单包含设置入口、模型窗口操作分组（显隐、穿透、置顶、鼠标移入隐藏）、
  可用的更新入口和退出；overlay 右键菜单额外包含打开前实时刷新的 Window tracking 动态子菜单（ADR-0101）。
- 启动项：Windows 使用当前用户的交互式登录计划任务，显式启用时按当前权限设置运行级别；
  已提权进程注册 HighestAvailable，未提权进程注册 LeastPrivilege（ADR-0095）。macOS 由
  `auto-launch 0.6.0` 写 `~/Library/LaunchAgents/{app_name}.plist`
  （`RunAtLoad`）。Production 使用该后端；命令固定为当前 executable 加 `--run-seconds 0`，
  默认不要求管理员权限或 TCC 授权；已设置管理员运行的应用须以管理员身份启用启动项（ADR-0095）。该能力只属于已发布的产品：开发构建的可执行文件是
  构建产物而非已安装应用，所以 `bongocat-app` 按构建环境判定，开发构建直接汇报
  `Unsupported(BuildEnvironment)`、不触碰平台，设置里的启动项整行按统一禁用样式置灰，并保留可见的 `unsupported_build` 文案（ADR-0051）。
- 启动权限：产品启动时以自身进程令牌的 `TokenElevation` 判断是否已提权，未提权时用 `rfd` 的
  原生系统弹框说明「属性 → 兼容性 → 勾选以管理员身份运行此程序」路径，并提供定位当前
  executable 的操作。检查非阻塞：主线程完成窗口、菜单栏等正常初始化后，由专用 worker 线程
  执行检查与提示，提示未应答或被关闭不影响任何产品窗口（ADR-0032「非阻塞执行修正」）。
  产品不原地提权、不写 HKCU/HKLM、不注册 service，提示也不持久化任何状态；
  每次启动重新读取真实令牌状态，已提权则完全不提示（ADR-0032）。

### 10.2 macOS

- 应用：GPUI/AppKit 主事件循环，平台 UI 操作固定在 main thread。
- 产品图标：`.app` 的 `Info.plist` 以 `CFBundleIconFile` 指向随 bundle 签名封装的 BongoCat 自有
  `.icns`；该键与 bundle 的其余生成键由打包工具写入，仓库只保留 `macos/Info.plist` overlay
  （`LSMultipleInstancesProhibited`、`NSPrincipalClass`），打包入口在签名前验证元数据与资源存在。
- Overlay：通过 `objc2` 创建透明 nonactivating `NSPanel`；无已保存 bounds 时以
  `350px` 作为 `100%` 的默认逻辑宽度，高度按 Cubism Core 返回的当前模型
  Canvas 宽高比自适应，两者再应用缩放设置；已保存 bounds 优先，允许通过窗口背景拖动。
  右键拖动缩放窗口：位移越过 `3px` 后按 `(dx + dy) * 0.5` 改 `overlay.scale_percent`
  （钳制在 `25–400`），窗口顶边不动（AppKit frame 原点在左下角，因此修正 origin.y），尺寸
  逐帧经 `setFrame:display:` 与重设的 drawable size 生效，mask 纹理随 drawable 尺寸重建，
  松手后缩放写回配置（ADR-0057）。
  `always_on_top` 开启时使用高于 macOS 菜单栏的 AppKit status window level（`NSStatusWindowLevel`，
  25），关闭时恢复 normal window level。菜单栏自身在 `NSMainMenuWindowLevel`（24）并压住同层级的应用
  窗口，因此处于该层级的模型窗口被拖进菜单栏区域后那部分不可见（issue #1155）；25 同时仍高于程序坞
  （20），并低于 AppKit 给 `NSMenu` 弹出菜单的 `NSPopUpMenuWindowLevel`（101），所以托盘菜单与模型
  窗口右键菜单依然显示在模型窗口之上。配置的 runtime snapshot 变化和任何 overlay 重建都必须立即重放
  当前层级，不能由其他路径覆盖。启用窗口跟随（`overlay.window_tracking`，ADR-0101）并锁定可见
  目标时，overlay 临时匹配目标的 `NSWindowLevel` 并排在其正上方，此期间不应用 `always_on_top`
  即时切换，窗口重建后立即重放跟随层级，退出跟随后恢复 `options.always_on_top`。未授予屏幕录制
  权限时 `kCGWindowName` 可能为空，选择器使用 `(#<window_id>)` 区分同应用多窗口，重启回连按
  owner 名匹配第一个可见窗口。
  `keep_inside_screen` 开启时，窗口必须完整落在所有 `NSScreen` 的 `frame`（含菜单栏与程序坞
  占用条）并集内，因此允许覆盖系统区域，负坐标保持有效；跨显示器摆放只要不越过桌面边界就不纠正。
  需要纠正时选择与窗口交叠面积最大的 screen，完全无交叠时选择中心距离最近的 screen，再收敛原点。
  创建、缩放/资源设置重建和模型重建立即收敛一个不可用的放置（窗口大于显示器时保留尺寸并把原点贴到
  显示器原点）；拖动后的收敛由 frame tick 驱动的延迟约束完成：窗口静止累计 1 秒后才移回显示器内，
  期间任何被观测到的位移都重新计时，因此跨显示器拖拽不会被打断。约束缓存最多 `500ms` 复用一次
  放置检查，显示器变化（含拔掉外接屏）在静止窗口下也会被重新评估并纠正。关闭时不执行该收敛，但
  完全离开现存显示器的持久化 bounds 仍按 state 恢复规则回退。
- Renderer：Metal + `CAMetalLayer`，drawable size 跟随 backing scale。
- Spaces：按配置设置 collection behavior 和 full-screen auxiliary。
- 输入：CGEventTap、状态校正、gilrs/IOHID 手柄。
- 菜单栏：`tray-icon 0.26.1` 在 macOS 主线程拥有 `NSStatusItem`，同一份直接依赖的
  `muda 0.21.2` owner 持有一个由托盘和 overlay 右键共用的 popup 根；状态图标使用 BongoCat 自有
  `resources/icons/tray-macos.png` 并作为 template image。overlay 右键通过 content `NSView` 在同一主线程
  调用同一棵菜单树，不借用托盘状态项。登录启动在 macOS 13+ Production `.app` 使用
  `SMAppService.mainAppService`。macOS 12 和 Development 构建明确报告 capability unsupported，不回退到
  废弃 API 或自行写 LaunchAgent。
- 发布：ad-hoc 签名、未公证分发限制和 TCC 权限说明。

平台 `unsafe` 必须集中在小型 wrapper，写明安全不变量并有 smoke test。业务和 UI crate 默认禁止 `unsafe_code`。

## 11. Live2D 与渲染

模型资源中的 `resources/background.png` 作为独立背景资产随渲染资源提交，在 drawable
之前绘制；背景缺失时保持透明 overlay，背景文件损坏则拒绝该模型提交。按键图片从
`resources/left-keys` 和 `resources/right-keys` 按目录绑定，当前按下键优先使用精确文件名；
HID 功能键 F1-F24 缺少专属 `F1.png`…`F24.png` 时回退到该模型共享的 `Fn.png`，左右修饰键同理回退到
`Control`/`Shift`/`Alt`/`Meta`；没有匹配资源时不绘制按键层，也不产生任何按键动作（见下）。**`Fn` 是这张
共享功能键图的名字，不是 Fn 键**：旧版输入层把"模型没逐键画图"的 `F<数字>` 重写成 `Fn`，两个预置键盘
模型出厂的共享图就在这个主干下，所以它既不改名也不迁移。左右修饰键的精确名是两侧各自的
canonical 名（`AltLeft`/`AltRight`、`ControlLeft`/`ControlRight`、`ShiftLeft`/`ShiftRight`、
`MetaLeft`/`MetaRight`），`Alt`/`Control`/`Shift`/`Meta` 只作为两侧共用的家族图；`AltGr` 是只对右 Alt
生效的旧名（见 ADR-0038），`Return` 是主 Enter 的旧拼写（见 ADR-0039），`Function` 是地球键的旧名
（见 ADR-0049）——三者都排在最具体名之后，用于兼容没有经过导入归一化的包。小键盘（HID `0x53`…`0x63`）的
精确名是 `NumLock` 与 Mver 词汇表的 `Kp*`，其中在主键盘上重复的七个键回退到主键盘的键位图
（`Kp1`…`Kp9`、`Kp0` → `Num1`…`Num9`、`Num0`，`KpEnter` → `Enter`，`KpDivide` → `Slash`）；
`NumLock`、`KpMultiply`、`KpMinus`、`KpPlus`、`KpDecimal` 在主键盘上没有对应键，缺图时不绘制。
预置模型的小键盘整块归左手，因为可复用的数字、Enter 和 Slash 图只存在于 `left-keys`（见 ADR-0040）；
导入模型的小键盘键按自身键位图目录决定手侧（见 ADR-0101）。键位词表
覆盖标准 104/105 布局、小键盘与 Apple 地球键的全部按键，范围是
`0x04..=0x65` ∪ `{0x67}` ∪ `0x68..=0x73` ∪ `0xe0..=0xe7` ∪ `{0xff03}`（八个修饰键 usage；`0x66`
`Power` 两边都不产出）。这是**词表覆盖的上界，不等于"两个 adapter 实际能产出的集合"**：`IntlHash`
`0x32` 与 F21–F24 `0x70..=0x73` 目前两个平台都产不出，仍然命名。命名**不以预置模型当前是否有图、
也不以今天有没有硬件能按**为前提：它是与模型作者的契约，模型提供 `Dot.png`、`Minus.png`、
`Delete.png` 等任何键位图都必须在不改产品代码的前提下生效。反过来，"某个 adapter 能产出某个 usage"
必须有该 adapter 自己的断言支撑，不得从这张并集推断——`Apps` `0x65` 就曾在这个并集里躺了很久，而
两个平台都没有映射，于是 `Apps.png` 永远画不出来（见 ADR-0041 修订与 TODO 第 90 项）；`hand` 归属
覆盖同一集合（含修饰键块，见 ADR-0041 事实 4 修订），因为 `InputState::model_snapshot` 会丢弃没有
hand 归属的按键，且该集合由契约测试遍历而不是由实现恰好用到的区间决定。

地球键是这套词表里唯一不在 HID Keyboard/Keypad 页的键：它的 usage 是 Apple 厂商页 `0xFF` 的 `0x03`
（`KeyboardFn`）折叠成 `0xff00 | usage`，即 `bongocat-render::GLOBE_KEY_USAGE` = `0xff03`。任何
`0x04..=0xe7` 式区间都覆盖不到它，所以命名、绑定和两处契约并集都必须显式写出。它的精确名是 `Globe`，
旧名 `Function` 作为末位别名；它与功能键的候选列表完全不相交（见 ADR-0049）。平台可达性：macOS 经
CGEvent keycode `63`（`kVK_Function`）以 `FlagsChanged` + `MaskSecondaryFn` 到达，Windows 的 Fn 键由
键盘固件处理、Raw Input 从不报告，所以没有 Windows 映射。同理，F13–F24 在 Windows 侧没有可依据的扫描码
（不猜值）、在 macOS 侧 Carbon 没有 `kVK_F21`…`kVK_F24`，`0x70..=0x73` 属于"命名到位但两个平台都不可达"。

**只有模型确实提供对应键位图时，按键才产生动作**（见 ADR-0042）：`bongocat-app` 在激活模型时用
`bongocat-live2d-render::KeyImageInventory` 读取该模型的键位图清单（与渲染侧加载共用同一次目录扫描和同一套
候选回退），并只把清单里能画出来的键写进 `InputBindings`。写入 runtime 的每模型绑定因此是
预置模型的"静态 hand 表 ∩ 该模型的键位图"：预置模型保留静态手侧并按键位图收窄；导入模型则在左右
目录中查找可绘制资源，优先原静态手侧，仅另一侧有图时绑定另一侧（见 ADR-0101）。缺图的按键不进入
`InputState::model_snapshot`，既不驱动 `CatParamLeftHandDown`/`CatParamRightHandDown`，也不产生按键层，
所以按键层与爪部反馈永远一致。判断在 runtime 之前完成，renderer 仍只消费不可变 `RenderSnapshot`，
不决定动作；该规则只覆盖键位图，鼠标指针/按键不属于键位图资源。功能键的范围与名字由
`bongocat-render` 的同一张 HID 表给出（`0x3a..=0x45` 与 `0x68..=0x73` 两段，中间是 PrintScreen
至方向键和数字键盘），避免按键图片解析和 runtime 绑定各自定义；没有 hand 归属的按键不产生按键层。

**手柄按键走同一条通道，词表是产品自己的**（见 ADR-0070）。`bongocat_render::KeyPress` 携带的是
带标签的 `KeyIdentity`（`Keyboard(hid_usage)` 或 `Gamepad(GamepadButton)`），不是裸 usage：手柄按钮
没有 HID Keyboard/Keypad usage，两族共用一个数字空间会让一类按键被当成另一类解析。每个按钮的图片名
就是 `GamepadButton` 变体名本身（`GamepadButton::key_image_name`），16 个按钮一一对应、互不重名，
因此类型和美术词表不会漂移。名字是产品词汇，不是 backend 词汇：旧 Tauri 输入层用
`format!("{:?}", Button)` 派生文件名，产物里 LB/RB 叫 `LeftTrigger`/`RightTrigger`、LT/RT 叫
`LeftTrigger2`/`RightTrigger2`、摇杆键叫 `LeftThumb`/`RightThumb`、方向键叫 `DPad*`；预置 `gamepad`
模型已按产品名重命名（`LeftShoulder`/`RightShoulder`、`LeftTrigger`/`RightTrigger`、
`LeftStick`/`RightStick`、`Dpad*`），导入路径在模型 store 把旧名改写为产品名
（`bongocat-model-store::key_names`）。手柄词表**没有**运行时旧名候选：`LeftTrigger` 在旧词表里已经是
肩键的名字，任何别名表都会把肩键或扳机键解析成对方的图。左右手归属同样由模型自己的目录决定——
`left-keys` 里的图画在左爪上、`right-keys` 里的画在右爪上，这与旧实现的判定一致，也让 Mver 转换按
`lefthand`/`righthand` 落盘的结果直接可用。缺图的按钮保持惰性（ADR-0042）；两个摇杆键另外驱动
`StickLeftDown`/`StickRightDown`，摇杆本身另有可见性参数并按下述规则带动爪子（ADR-0082）。

**按键层画在哪个四边形上由按键图自己的尺寸决定，不是恒定等于画布四边形**（见 ADR-0037 修订）。
`ModelBounds::from_canvas` 给出模型画布在模型空间的四边形，背景就画在它上面；按键图则先经过
`bongocat-render` 的 `legacy_key_overlay_bounds`：BongoCatMver 把按键图画在窗口原点、一图素对一窗口
像素，而模型画布居中画在同一个窗口里，因此按键图比画布左移 `(窗口宽 − 按键图宽) / 2` 图素。窗口宽取
该图自身较大的一边——按键图就是画布在窗口里的尺寸，窗口不会比它窄，作者不按画布尺寸设窗口时用的是
包含它的正方形——所以按键图宽 ≥ 高时偏移为 0，画布四边形原样返回，出厂预置模型与所有宽按键图模型
都不动；只有比宽更窄的按键图（例如 issue #1129 的 986×1000 对 1000×1000 窗口）才左移。
这条规则在双平台渲染器里对每张按键图各建一个四边形缓冲，背景仍用画布四边形，因此旧包与新包、
`resources` 里任何分辨率与宽高比的按键图都落在同一套几何里，不需要重写已转换的模型资源。


列表，双平台渲染器都按这个顺序绘制且都没有深度附件或深度模板，因此**列表里最后一项就是最上层**；
z 序完全由列表顺序决定，渲染器没有额外状态。`model.show_all_pressed_keys` 决定这份列表的内容：

- 关闭（默认，兼容模式）：`InputState::model_snapshot_with_filter` 对每只手只保留一个"最后按下且仍
  有效"的按键，左右手各至多一个，按左手先、右手后写入列表。
- 打开（叠放模式）：每一个仍按住、且模型为它提供了键位图的键都进列表，按
  `PressedRecord::pressed_at` 与可靠输入队列的 `pressed_sequence` 从旧到新排序。单调时钟是毫秒精度，
  快速连击会落在同一毫秒内，只有 sequence 能给出全序。

两种模式都不改变 pressed state、释放路径和 `CatParamLeftHandDown`/`CatParamRightHandDown`：只要有任意
一个绑定到该手的键仍按住，该手就是按下的。`resolve_key_overlays` 只做"按键 → 资产"的解析，不再按手
折叠；两个按住的键解析到同一张图时（`Fn` 家族回退、小键盘复用主键区图）只画一次，先按下的那个占住
底层。列表容量固定为 `KeyPressSet::CAPACITY`，溢出时丢最早按下的那几个。


### 11.1 Cubism 边界

```text
Official Cubism Core binary
          |
   raw Rust sys bindings
          |
  Moc / Model safe wrappers
          |
model evaluation + render snapshot
```

- Core 二进制按平台分发，版本、hash、来源和许可证记录在构建清单中。
- 当前验证基线固定为 Cubism Native `5-r.5` / Core `06.00.0001`；升级必须重跑
  header/binding provenance、目标 ABI、三个预置 Moc、offscreen/enhanced rendering
  fixture 和双 renderer 门禁。
- raw binding 只由精确锁定的离线生成工具从 hash 固定的官方 header 生成；生成配置、target ABI、libclang 版本和输出 hash 必须进入 provenance，禁止手改生成代码。
- 维护者提供并批准用于开发的固定基线已存入 `vendor/cubism/5-r.5`，包括
  Core、官方 header 和由该 header 生成的 target binding。公开发布前另行核对
  attribution 与再分发清单；该发布工作不阻塞本地功能实现和开发提交。
- 原始指针不离开 safe wrapper；Moc 必须比 Model 活得更久。
- Core 全局日志 callback 只在 callback 生命周期内有界复制至多 512 bytes，并以容量 128 的
  非阻塞队列交给专用 Rust worker；callback 不获取 writer mutex、不转义/格式化文本、不执行文件 I/O。
  worker 通过 application/Core 共用的文本 writer 写入当天的 `cubism-core-YYYY-MM-DD.log`；Core callback
  不提供可信级别，因此原始 message 固定按 `debug` 过滤，实际 Core/renderer 失败仍由 app owner 以
  `error`/`warn` stable code 记录。全局 callback-slot 竞争、队列满、停止后的迟到 callback 都只增加
  匿名 dropped 计数。关闭时先注销 Core callback，拒绝新记录，再排空已接收记录并 join worker；
  Core message 与日志路径不进入 runtime、UI 或 diagnostics export。
- 不把未经验证的新纯 Rust Cubism 兼容 crate 作为生产基础。
- `.model3.json`、motion、expression、physics 和 pose 兼容性由 fixture 验证。
- motion3/exp3 的字节解析、曲线/fade/loop/UserData 求值和 expression Add/Multiply/Overwrite
  混合由 `bongocat-live2d-playback` 纯数值完成；`bongocat-live2d-render` 从 `CommittedModel`
  读取并准备 `RenderResources`，`bongocat-live2d` 再做 Core ID/range/part 校验并把结果写入 Core。
- 每帧从 Core 默认 parameter 和模型初始化时捕获的 part opacity 开始，依次应用 motion、
  expression、类型化产品输入、自动 EyeBlink/参考 Breath、physics3（已声明时），最后调用 Core
  update；这与固定 Mver 参考实现的更新顺序一致，使 neutral pointer input 不会抹掉角度呼吸，
  physics 也能看到产品输入。自动 Breath 使用 Mver 的固定 Cubism Framework 参数集合
  `ParamAngleX/Y/Z`、`ParamBodyAngleX` 和 `ParamBreath`，按各目标的 offset/peak/cycle 计算，
  再以 `current + value * 0.5` 的加法贡献写入并按 Core 范围 clamp；不能把 Breath 目标向当前值
  插值，否则鼠标角度会被削弱。它不要求 model3 存在 `Breath` 组。model3 首个
  `Parameter`/`Breath` 组仍可声明最多 64 个额外 ID，并保留既有的 model-range blend 语义；
  固定 ID 不重复驱动，缺少该组也不影响
  固定参考目标。声明的 physics3 由 `bongocat-model` 做有界解析、由 `bongocat-live2d` 按 R5
  结构执行固定步进、惯性、延迟和输出插值；旧版资源省略 `Meta.Fps` 时使用当前单调 frame delta，
  不臆造固定频率，但显式提供的 FPS 仍必须是有限正数；未知输入/输出安全跳过，pose 仍未实现。
  physics3 设置项的 `Output` 可以为空数组：官方 schema 只要求该键存在而不约束长度，编辑器
  导出的模型普遍带有「模拟了粒子但不写回任何参数」的设置项，求值器按同一语义跳过它的写回而
  不因此拒绝整个包（ADR-0077）；输入项非空和至少两个顶点仍然是硬要求。不得把
  有符号正弦直接钳到单边参数范围，也不得按满量程绝对覆盖参数。completed motion 仍以 clip
  声明时长对应的完整求值样本参与这一步，因此默认值逐帧恢复不会抹掉动作最终姿态；该样本保留
  自然结束 fade 的权重，显式停止的外层正弦权重再与 motion 原有权重路径相乘。`PartOpacity`
  motion curve 遵循 R5 Framework 语义，按 curve ID 写入 Core part-opacity sink，和普通 parameter
  curve 使用独立的目标表与权重路径；每帧先恢复初始 part opacity，因此 stop、替换或不含该 part
  的后继动作不会残留旧值。model3 `Groups` 由模型索引保留并校验；motion `Model` target 中
  `EyeBlink` 对匹配的 Parameter curve 做乘法、`LipSync` 做加法，对未被 Parameter curve
  覆盖的首个同名 Parameter group（最多 64 个 ID）使用 motion fade 插值。`Opacity` 作为
  独立 model opacity 进入 `RenderSnapshot`，只在 renderer 的模型颜色合成中与 drawable opacity
  相乘，不参与 mask 生成；窗口 presentation opacity 不进入逐 drawable alpha，而是在模型、背景、
  按键和 mask 完成合成后由平台最终 surface 统一施加，并保持到后续 motion opacity curve 更新或模型切换。
  expression 的 Add/Multiply/Overwrite 和正弦淡入淡出由 `bongocat-live2d-playback` 纯函数计算；
  替换期间最多保留上一层与当前层，淡入完成后将当前层权重锁定为 `1.0`，稳定后只保留并持续
  应用最新 expression，直到被下一次有效 expression、成功的模型切换或 shutdown 清理；测试时钟
  回退不会重新启动已完成的淡入。内存和每帧成本保持有界。产品输入与 reference Breath/physics
  的组合顺序遵循本节前述 Mver 顺序。
- 模型加载采用 prepare/commit/rollback，失败时保留当前可用模型。
- 模型切换是 CPU/GPU 两阶段提交：runtime 先保留旧 active model/bindings，准备新的
  Cubism generation，并随候选 `RenderSnapshot` 发布一次性强类型 commit token；平台
  renderer 只有在纹理、mesh、mask 和 pipeline 资源全部准备成功后才能确认。runtime
  收到匹配 token 的确认后才替换产品事实状态；renderer 拒绝时双方继续使用旧模型。
- 普通 render frame 使用独立单调 transport sequence，可以按 latest-value 合并；模型
  commit feedback 使用不可覆盖的可靠单槽并且同时只允许一个候选 generation，不能被
  普通帧、cursor 或输入事件合并。等待 GPU 确认期间可靠输入仍由旧 bindings 消费。

官方 Cubism Framework 的动作、physics3 等逻辑必须在 Phase 0 验证 Rust 实现的兼容性；当前
physics3 只覆盖已验证的 v3 结构与 R5 数值路径，pose、完整黑盒轨迹和未覆盖的平台/资源边界仍
须形成 go/no-go ADR，不能绕过该门槛扩大实现范围。

### 11.2 Renderer

GPUI renderer 与 Live2D renderer 完全分离：

```text
RenderSnapshot
├── model opacity / horizontal mirror / drawables / offscreens / order / opacity / masks
├── color + alpha blend / multiply + screen color
├── vertex / uv / index buffers
├── texture ids
└── transform / viewport
        ├── Windows D3D11 renderer
        └── macOS Metal renderer
```

renderer 负责遮罩、混合、裁剪、纹理上传、dirty flag、present 和 GPU 生命周期；不读取配置、不决定动作、不访问 GPUI entity。模型、背景和按键先在 premultiplied render target 中按模型 alpha 完成合成；窗口呈现 opacity 不再乘入每个 drawable，而是在合成完成后由 Windows DirectComposition visual effect 或 macOS `NSPanel` 对最终 surface 统一施加一次，避免多层 Live2D 互相重复衰减。Core 的 `double_sided` 必须同时驱动 D3D11/Metal 的背面剔除状态。水平镜像会反转三角形 winding，因此单面 drawable 在镜像时必须改用相反的剔除面；D3D11 与 Metal 都以 counter-clockwise 为正面，背景和按键 overlay 不剔除。

Cubism Core 在每次 `UpdateModel` 后的 drawable dynamic flags 必须随 `RenderSnapshot` 一起复制，
并在 `ResetDrawableDynamicFlags` 前完成读取。v1 中 drawable index topology 在同一 model generation
内不可变，backend 检测到变化即拒绝该 snapshot；Windows 与 macOS 只在
`vertex_positions_changed` 时重写对应 vertex buffer，render order、visibility、opacity 与颜色仍以
同一帧 snapshot 更新 CPU-side draw state。

所有 v1 PNG RGBA 贴图（Cubism texture、背景与按键 overlay）遵循 ADR-0063 固定的
encoded-space 兼容契约：Windows 使用 `R8G8B8A8_UNORM` texture view 和
`B8G8R8A8_UNORM` composition/render target，macOS 使用 `RGBA8Unorm` texture view 和
`BGRA8Unorm` drawable。两端 shader 都不得加入 sRGB decode 或 encode；normal、additive 与
multiplicative blend 使用相同的 premultiplied 输入。clipping mask 只携带 alpha，保持
UNORM，避免对 coverage 作颜色空间转换。

该契约是为兼容历史 Mver 观感而作的产品选择，不是对实际 Mver 二进制来源链或跨平台像素
一致性的既成证明。精确 Mver build provenance、背景/按键上传语义和目标硬件 readback 仍是
TODO 的验收门禁。若未来要切换到物理 linear-light 合成，必须同时修改两端的 texture view、
composition attachment、shader 和跨平台像素 contract，不能只改一个平台。v1 不解释或转换
嵌入 ICC/wide-gamut profile；模型导入将此类颜色管理作为明确的后续能力，而不是让平台默认
行为决定结果。系统级显示色彩管理仍存在平台差异：macOS Core Animation 与 Windows
DirectComposition 对最终 surface 的显示转换不同，因此同一组 encoded 值在广色域显示器上的
绝对观感仍可能不同；这属于合成器行为，不由 renderer 消除。

窗口圆角是 overlay 窗口自身的形状属性，与模型、动作和输入无关。`overlay.corner_radius_percent`
按窗口宽高的百分比给出四个角的椭圆半径：`N%` 表示水平半轴为窗口宽度的 `N%`、垂直半轴为窗口
高度的 `N%`，与旧版 CSS `border-radius: N%` 相同，因此同一个数值在非正方形窗口上产生的水平
圆角比垂直圆角更大；`0` 保持直角，`50` 时四条弧线相接、内容被裁剪为窗口的内切椭圆。renderer
在片元着色器中按 drawable 像素位置求该椭圆的 coverage，并把它乘进每次绘制的 alpha，因此圆角
只改变窗口边缘的合成结果，不改变 `RenderSnapshot`、模型资源、绘制顺序或 blend 模式。该值只
作用于 overlay 窗口；GPUI 设置窗口和其他产品窗口保持各自的平台边框。Windows 圆角与屏幕范围约束
在现有窗口上更新，普通窗口模式暂停圆角裁剪；macOS 改变这两项仍重建原生窗口资源。缩放通过
现有窗口与 renderer 原地调整，不透明度则更新最终 surface 的 presentation alpha，二者都不应
因为设置变化替换 HWND/NSPanel。

指针悬停动作是 overlay 窗口的临时呈现状态，不是窗口可见性。`overlay.pointer_hover_action` 决定指针
进入 overlay 窗口矩形并停留 `overlay.hide_on_pointer_hover_delay_seconds` 之后发生什么：

- `off` 不做任何事，指针链路不被读取；
- `hide` 把窗口的呈现 alpha 淡到 `0` 并强制指针穿透；指针离开窗口矩形后按同样的时长延迟淡回
  `opacity_percent`，并把穿透恢复为 `overlay.click_through`；
- `reposition_random` 把窗口**临时挪开**到当前所在显示器上的一个随机位置，保持可见，既不淡出也不
  改变指针路由；指针离开它原来所在的那块矩形之后，窗口搬回原处。

三个动作都不隐藏或销毁窗口，runtime 的 overlay visibility 不受影响，frame source 继续按
`overlay.maximum_fps` 出帧，shutdown 顺序不变。隐藏期间穿透强制为开，因此不可见的 overlay 不会
吞掉本该落到下层窗口的点击。

淡入淡出复刻旧版 CSS `transition-opacity-300` 的 `300 ms`，但按「从过渡起点起算的绝对经过时间」
求值，而不是按帧累加：同样的时间点在不同帧率下得到同一个 alpha，60 FPS 与 240 FPS 的采样结果
一致。首版按线性插值，不复刻旧版 CSS 的 `transition-timing-function`：该曲线来自样式框架默认值、
未在旧版代码中显式声明，因此不视为已冻结的行为。命中测试用指针采样与窗口矩形的半开区间比较
（`x >= left && x < left + width`，纵向同理），因此相邻显示器共享的边界像素只会落在其中一个窗口内。
命中测试读采样里**指针自身的位置**，而不是模型跟随的位置：`input.mouse.force_move` 打开时后者由
相对位移累加而来（见 ADR-0081），是对指针位置的估计而非指针位置本身，用它做命中测试会让同一个
手势因为鼠标走到窗口的路径不同而得到不同结果。两个位置都由平台适配器在同一条采样里发布。
平台采样与窗口矩形的坐标空间不同时必须在 owner 内换算，不允许把平台坐标泄漏给 runtime 或 renderer。
圆角窗口的透明角落仍算在窗口矩形内，与旧版一致。

换位是**位移而不是搬家**：挪开时记住窗口原来的矩形，之后只要指针不再位于那块矩形内就把窗口搬回去。
判据是指针要离开**原矩形**、而不是要离开挪开后的窗口——挪开的用意本来就是「指针留在原地，窗口让开」，
所以挪开后的窗口那里通常没有指针；盯住原矩形等于在问「用户是不是已经去别处了」。指针追着模型跑到
新位置同样算离开原矩形，此时窗口先搬回原处（位移必须先释放，不会连续挪第二次）。

目标位置与返回时机都由平台无关的 `reposition` 模块计算，平台 owner 只负责读窗口矩形、枚举显示器和
应用新原点。三条不变量保证它不会变成循环、不会把模型推出桌面、也不会把模型留在用户没放的地方：
触发是边沿式的（一次进入只触发一次，指针不动就不会重复挪动）；同一时刻只有一个原矩形，位移未释放
前不会再次挪动；目标始终落在窗口当前所在显示器内且尺寸不变，因此放置约束永远不需要把它拉回来。
位移一定会被释放——指针离开原矩形、动作被改成 `off` 或 `hide`、或指针链路失去可信度，都会让窗口
搬回原处。随机取位优先选择不含指针的位置，并排除窗口当前所在的位置；显示器与窗口同尺寸时无处可去，
保持原地，且不会因此留下一个待释放的位移。

换位只有随机取位一种，没有「移到屏幕另一侧」：镜像对「居中」是不动点，接近中心时位移也趋近 0，
而窗口有几百像素宽，指针落在窗口靠中间的位置时新矩形照样盖着它——恰好在最需要它的时候失效。要修
就得逐级兜底到「跳到屏幕边缘」，那时它既不比随机可预测、又比随机突兀。均匀取位没有这个盲区。

指针采样缺失、或平台输入服务不在 `Running` 状态时一律视为「不在窗口内」。这条降级规则保证指针
链路失效时 overlay 最坏情况是保持可见，而不会永久停在全透明且穿透的状态；对换位而言它同时意味着
「没有可信指针 = 指针已不在原矩形」，因此一个已经挪开的窗口会被搬回原处，而不是因为采样断掉就永久
停在别处。隐藏与 `opacity_percent` 共同决定最终 alpha。改变不透明度只更新现有 surface 的
presentation alpha；动作与延迟本身也在 frame tick 内原地生效，不触发原生窗口重建。

「按住修饰键以恢复交互」是这两个临时状态之上的一个开关，而不是第三个状态机。
`overlay.hold_modifier_to_interact` 设置后，平台 owner 在每次 frame tick 内把它与 runtime snapshot
里的 `input.pressed_modifiers` 相与：按住期间悬停隐藏按「关闭」处理（状态机复位、alpha 淡回
`opacity_percent`），并且最终穿透判定从 `click_through` 收窄为 `click_through && !held`。因此
一只配置成「鼠标穿透 + 悬停隐藏」的猫仍然可以被抓住拖动，不必先关掉设置再打开。松开键后两者
立即恢复，指针通常仍停在窗口内，因此悬停延迟重新开始计时而不是恢复一个已经过期的截止时间。
该字段只读不改：落盘配置、runtime 设置与 overlay options 都保持用户原值，忘记哪个键也不会在
下一次按住时改变行为。

`input.pressed_modifiers` 是 runtime pressed set 在八个 HID 修饰键词汇表（`0xE0..=0xE7`）上的投影，
左右两侧各占一位。它存在的理由是现有两条读法都答不了这个问题：snapshot 只有按键计数，而模型投影
会丢掉当前模型没有对应按键图的键——修饰键恰好就是模型不会提供的键。因此设置页的录入控件也读它，
而不是读 GPUI 的按键事件：GPUI 把修饰键报告为不带键身份的布尔标志变化（macOS 上按修饰键根本不
产生按键事件，Windows 上左右 Shift 的虚拟键码落在同一分支），既分不出左右，也没有可供录入的
按键事件。控件因此是「按住」语义而非「点按」语义，这也正好是设置本身要求用户做的动作。

无操作隐藏与悬停隐藏是同一呈现通道上的第二个临时状态。`overlay.hide_on_idle` 开启且
`overlay.hide_on_idle_delay_seconds` 内没有任何新输入时，overlay 把 alpha 淡到 `0` 并强制指针穿透；
任意新输入重新开始计时并淡回 `opacity_percent`。它的「活动」判定只读 runtime snapshot 里的三个输入
计数器：输入事件序号、指针采样时间戳、手柄轴已发布样本数。三者任一变化都算一次新活动；鼠标停在
原地不产生新采样，因此不会把闲置状态续期。平台 owner 不自己监听全局输入，也不新增平台 API。
两个状态机的 alpha 相乘、穿透取或，因此任意一个生效都不会让 overlay 停在透明但吞掉点击的状态。
输入服务不在 `Running` 状态时无操作隐藏同样关闭，避免输入链路失效时永久隐藏窗口。窗口、frame
loop 与 runtime overlay visibility 都不受影响，shutdown 顺序不变。

原生 overlay 窗口创建后默认保持隐藏。平台 owner 只有在对应 renderer 已成功完成至少一次
非空帧 draw/present 后才允许首次显示；启动、隐藏后重显、设置导致的窗口重建和模型切换重建
都遵守同一顺序。首帧提交或验证失败时窗口保持隐藏，模型准备失败仍保留当前可用窗口与模型，
不得暴露未初始化 swapchain/drawable 造成黑框或不透明闪烁。

overlay 隐藏时不连续消费或 present 普通动画帧，latest data frame 继续在 transport 中合并；
可靠 model commit 被消费时淘汰早于候选 generation 的旧 data frame，避免重显回退 GPU owner。
带 model commit token 的可靠控制帧仍由 `100 ms` 上限的隐藏 tick 单独消费：候选 GPU owner
完成一次隐藏 draw/present 验证后回报 prepared 并替换旧 owner，失败则回报 rejected 并保留旧
owner。后续重显必须先同步当前 latest frame、再次成功 present，再显示已提交的候选窗口。

renderer 的模型资源准备结果通过稳定项目 error code 回到 runtime，不返回 GPU handle、
平台对象或任意字符串协议。候选准备失败只结束对应模型 command，不得终止 frame loop、
清空当前 GPU model 或让 runtime 提前宣布候选模型 active。

临时 presentation unavailable（例如 macOS `CAMetalLayer` 未交付 drawable）不是模型或设备
准备失败：frame source 必须以单调、有限的退避延迟重试，成功 present 后重置；不得把重复临时
不可用写成 failure 日志或停止 frame source。候选模型的可靠 commit token 必须保留至实际首帧
成功，不能因临时 drawable 缺失被拒绝。未知 D3D11 present/device-loss 仍按明确 HRESULT 恢复策略
处理，不能笼统归类为临时成功。

Linux 阶段再决定增加 Vulkan/OpenGL backend，或基于数据迁移到 wgpu。首发优先保证 Windows/macOS 透明窗口的确定性。

### 11.3 Motion 音效

- `bongocat-audio` 使用精确锁定的 `rodio 0.23.0`，只启用 output playback 与 FLAC；
  rodio/CPAL 类型不进入 runtime、model、UI 或 renderer 公共接口。
- runtime 只在 motion priority 与资源解析均成功后，通过固定容量有序队列非阻塞发布
  强类型 `Prepare`/`ActivatePrepared`/`Play`/`Stop`。解码、文件 I/O 和设备创建全部由独立 worker 执行。
- renderer 与 audio 对候选模型并行 prepare；audio worker 将去重 sound 解码为 immutable PCM，二者完成
  或 audio 已稳定降级后才 commit 模型。`ActivatePrepared` 只保留活动模型 cache；output stream 的惰性打开由
  audio owner 执行且不能阻塞 model 或 motion。已活动模型的 motion 在同一 runtime command 中发布缓存 `Play`
  并启动 motion；不得等待 mixer position、设备回调或轮询音频诊断。audio owner 优先使用 512-frame buffer，设备拒绝时回退默认 sink。
- 同时最多一个 motion voice。新动作（包括没有 sound 的动作）、显式停止、禁用音效、
  成功模型 commit 和 shutdown 都停止旧 voice；被 priority 拒绝或加载失败的动作不改变
  当前 voice。
- model3 sound 相对路径必须先通过模型包规范化与包根约束，再由 runtime 组合为本地路径；
  audio backend 不解析 model3，也不接受 URL 或未验证的模型引用。
- 文件、解码、输出设备和队列故障只更新匿名诊断，不改变 motion、input 或 render 状态。
  满载恢复丢弃不可信 backlog 并停止 voice，禁止阻塞输入边沿。
- motion3 UserData 由 Live2D evaluator 保留并按单调 elapsed 的 `(previous, current]` 区间
  产生强类型 occurrence；循环跨越不重复，时间回退不重放，单 tick 最多发布 256 项并
  对跳过数量计数，避免睡眠恢复后的无界分配。

## 12. 配置、模型与安全

应用身份：

```text
com.ayangweb.bongo-cat
```

构建产物携带不可变的 `Development` 或 `Production` 环境。环境由构建入口显式选择，运行时参数、环境变量和设置项均不能切换。两个环境使用相同 schema 和相对目录结构，只改变数据根目录：

正式 app 使用 Cargo feature 选择环境：默认不启用 `production`，即 Development；Production
build/package 必须显式启用 `bongocat-app/production`。packaging 继续校验 `--environment` 只接受
`development`/`production`，并只在 Production 时给子 Cargo 命令添加该 feature。运行时不读取
`BONGOCAT_BUILD_ENV` 或其他环境变量。正式 `Application::start` 只以编译期环境调用当前平台 path
resolver，不接受外部 `StorageLayout`、根目录或生产路径覆盖；隔离临时根注入只存在于显式
`storage-test-injection` Development 测试产物，Production 与该 feature 的组合在编译期失败，
默认产品 CLI 和 API 均不包含该入口。

| 平台    | Development                                                         | Production                                                         |
| ------- | ------------------------------------------------------------------- | ------------------------------------------------------------------ |
| Windows | `%APPDATA%\com.ayangweb.bongo-cat\development\`                     | `%APPDATA%\com.ayangweb.bongo-cat\production\`                     |
| macOS   | `~/Library/Application Support/com.ayangweb.bongo-cat/development/` | `~/Library/Application Support/com.ayangweb.bongo-cat/production/` |

每个根目录包含 `config.json`、`window-state.json`、`models/`、`model-overrides/`、`backups/`、`logs/`、`updates/` 和 `locks/`。`model-overrides/` 是预置模型用户侧内容的命名空间（每张替换封面一个 `<id>/resources/cover.png`），因为预置包位于 app 包内、不可写；它与 `models/` 一样只被设置页与 app 层写入。锁、单实例命名、更新 channel 和诊断同样按环境隔离；任何环境不得读取、写入或 fallback 到另一个环境。`updates/` 是保留给更新的环境私有命名空间：当前 `cargo-packager-updater` 使用进程临时文件/目录下载和暂存载荷，不落在该目录下，因此 `updates/` 当前无写入方，仅作为环境形状契约的一部分保留。`StorageLayout` 只描述这些用户数据路径；安装器使用平台 `InstallationLayout` 描述 product files root，不能从用户数据根推导或操作安装目录。

预置模型属于 product files：macOS 从 `BongoCat.app/Contents/Resources/models` 解析，Windows 从
`bongocat-app.exe` 同级 `resources/models` 解析。仅未打包的开发二进制可在该相对路径缺失时回退到
仓库 `resources/models`；安装产物不得依赖源码树、当前工作目录或用户数据目录。

要求：

- BongoCat 配置从全新 schema 开始，不读取、不探测、不导入旧 Tauri/Pinia store。
- JSON key 使用 `snake_case`，字段按当前领域语义命名，不提供旧字段 alias。
- 初始版本是全新的，当前完整配置统一使用 `schema_version: 1`。v1 直接包含完整的
  `model.selected_model: { id, source }`、用户导入模型的元数据列表 `model.imported_models` 与内置
  模型的列表 `model.built_in_models`。imported 记录包含稳定唯一的 `id`、可编辑 `title` 与必填的
  `input_mode`（`standard`、`keyboard` 或 `gamepad`）；built-in 记录只包含 `id` 与 `title`，其模式
  由构建拥有的稳定 id 派生。普通包在 staging 提交前通过 `left-keys`/`right-keys` 资源判定模式，
  判定失败直接拒绝导入；不从标题或路径生成模式。两个元数据列表各自判重：列表内 `id` 不得重复，
  `title` 去除首尾空白后不得为空。`built_in_models` 为空表示所有内置模型都还用构建给的名字，
  它没有任何导入、删除或裁剪路径；`input_mode` 不参与 `{ id, source }` 身份。输入配置使用
  `input.gamepad.stick_dead_zone` 和 `input.gamepad.trigger_dead_zone`；两个 dead-zone 都必须是
  `[0, 1)` 的有限数。模型随机播放由 `model.random_behavior.mode` 与
  `model.random_behavior.interval_seconds` 成对表达：mode 是 `off`（默认）、`expressions`、
  `motions` 或 `motions_and_expressions` 的单一枚举，关闭是它的一个取值而不是独立布尔门禁；后者为
  `[1, 3600]` 秒且默认 `30`。两者直接进入当前 v1，不读取旧字段。`model.gamepad_auto_switch` 直接包含当前 v1：门禁
  `enabled` 默认 `false`，`connected_model` 与 `disconnected_model` 是完整 `ModelIdentity` 或
  `null`，`null` 是默认值并表示「上次在该输入族上使用过的模型」；该「上次使用」是
  Application 的会话状态而不是配置字段（ADR-0071）。`model.toggle_repeated_expression` 直接包含当前 v1 且默认 `false`，带 `#[serde(default)]`：
旧文档没有这个键时读出 `false`。`model.remember_last_expression` 与
  `model.last_expressions` 直接包含当前 v1：门禁默认 `false`，列表每个元素是一个
  `{ model: ModelIdentity, expression }` 记录且同一模型最多一条，列表默认为 `[]`。
  记录与门禁分离：记录只由用户主动触发的 expression command 产生，随机行为播放的
  expression 不写入；门禁只决定模型成为当前模型时是否播放自己那条记录，不决定是否记录，
  因此关闭再打开恢复的是用户原本选过的表情。没有记录、或记录中的表情已不在模型包内时
  模型保持自己的默认表情。删除导入模型时该模型自己的记录在同一次提交中清除，
  `model` 语义详见 `shared/config/contract.md`。overlay visibility 属于 runtime 会话状态，
  不写入 config；设置页使用
  `settings.overlay.hide_model_window.label` 将其投影为“隐藏模型窗口”开关，开关选中表示已隐藏，默认未选中。
- 开发期间不读取或转换任何早期中间结构，不实现 schema migration、字段 alias 或版本兼容
  分支。新增字段直接更新当前 v1 的 Rust 类型、JSON Schema、默认值和 fixture。解析入口保留显式
  版本检查并拒绝非 v1 数据；首次正式发布后的后续版本再以该发布版为基线单独设计迁移链。
- 写入使用同目录临时文件、flush、原子替换和提交后验证；替换前把当前配置封装为带格式版本、
  墙上时间、源 schema 和 revision 的环境内备份。每个环境只管理 `config-*.json` 自有命名空间，
  按持久排序键保留最新 8 份且总计不超过 8 MiB；系统时钟回退不得让新备份被误删，未知文件
  不参与清理。备份写入或收敛失败时保留当前配置；原子替换后的重读、typed validation、revision
  或值比较失败时逐字节恢复替换前配置，固定 temp 不得残留，后续启动必须可以重新尝试提交。
- 正式配置提交先以只创建方式写入并 flush 固定的同目录 `config.json.tmp`，再使用平台原子替换
  提交 `config.json`。启动在同一 writer lock 内先处理残留 temp：有效 current 优先并把有效 temp
  归档为 stale；current 缺失或损坏时才提升有效 temp；无效 temp 单独归档且不覆盖 current；非 v1
  schema temp 原样保留并明确报错。stale/invalid 归档共用每环境最多 4 份、总计 8 MiB 的自有
  命名空间，未知文件不参与清理。仅启动恢复以 10 ms 间隔重试 writer lock 最多 1 秒，普通提交
  仍立即报告竞争；app 只保留不含路径、原始字节或 I/O 文本的匿名恢复动作。
- 当前配置属于 v1 但 parse/validate 失败时，只在同一 writer lock 内从新到旧检查自有备份，
  同时验证 envelope 格式、源 schema、源 revision 和完整 typed config。找到第一份有效备份后，
  将损坏原文写入 `config-corrupt-*.bin` quarantine，原子写回该配置并重新读取验证。
  没有有效备份时，直接 quarantine 损坏原文、原子写入并验证当前 v1 默认配置。两条 fallback
  都返回普通可用配置，没有 `RecoveryRequired`、recovery-only settings window、snapshot 恢复字段、
  `RestoreDefaultConfiguration` command 或“恢复后必须重启”流程。非 v1 schema 仍按当前 v1
  的严格版本入口报告 unsupported，禁止自动转换、downgrade 或覆盖未知格式。
- 配置写入将权限/只读文件系统、存储空间/配额不足和 temp 目标占用分类为稳定的匿名失败原因；
  settings 只显示可操作的项目文案，不泄漏路径或操作系统原始错误。写入只清理由当前调用成功创建的
  temp；若固定 temp 已被文件、目录、符号链接或并发创建占用，则保留该条目和 current 并明确失败。
  权限与磁盘满在 temp 创建前后都必须可受控注入，验证失败不改变当前 snapshot/revision。
- `OpenConfigBackupLocation` 是强类型 command，打开当前构建环境的 `backups/`；自 Diagnostics 页面
  移除后它没有 UI 入口，只由 settings service、隔离 smoke 与排障路径使用；
  路径只由 Application 从正式 `StorageLayout` 派生并传给 platform adapter，不进入 command、
  snapshot、错误或 GPUI Entity。platform adapter 先验证绝对目录并 canonicalize，再通过 `opener`
  crate 交给系统默认程序；成功只返回当前 snapshot 且不推进 revision，失败只返回
  `BackupLocationOpenFailed`。
- `config.json` 只包含用户设置；窗口布局写入 `window-state.json`，pressed state、权限结果和模型解析缓存不持久化。
- `window-state.json` 使用独立 v1 schema，保存设置窗口的逻辑坐标、尺寸与 maximized 状态，以及 overlay
  的坐标与尺寸；不读取或转换开发期间出现过的其他结构。坐标支持多显示器负值并设有有限范围，
  设置窗口尺寸限制为 `640x480..16384x16384`，overlay 尺寸限制为
  `64x64..16384x16384`。缺失、损坏、越界、未知字段或读取失败只回退到鼠标当前所在显示器
  居中的默认尺寸，不得阻塞 config 或 runtime 启动；非 v1 window state 回退显示且不被覆盖。
- window state 通过环境内独立的 `window-state.writer.lock` 和原子替换提交，提交后重读 typed window state，失败恢复
  替换前 bytes；它不进入 config revision、backup 或 quarantine。GPUI bounds observer 对连续变化
  合并 150 ms 后通知 settings worker，overlay frame source 仅在几何真正变化时通知同一 worker；
  正常 shutdown 前仍强制 flush。配置提交、模型切换和窗口重建必须保留另一窗口已保存的几何，
  窗口完全离开当前显示器时回退到鼠标当前所在显示器居中，fullscreen 不持久化。
- 模型导入防止路径穿越、符号链接逃逸、压缩炸弹和覆盖现有用户数据。
- 模型来源只有一种：用户通过文件夹选择器或窗口拖放提供的文件夹，就地读取后复制进 store 自己的
  staging。压缩包来源与它的解压边界已随实现一并移除（ADR-0036 已撤回，见该 ADR 的撤回说明）；要恢复
  时先与维护者确认。
- 嵌套模型文件夹由 settings worker 调用 model store 只读发现：复用包的深度与条目预算，
  拒绝链接、路径逃逸和包含目标 store 的来源，按相对路径排序。识别模型根后停止向资源目录
  继续发现；普通包复用包验证与输入模式分类，Mver 源保留整组模式。单个嵌套模型自动进入
  原导入流程；多个模型复用 GPUI Kit Dialog/Checkbox 展示所选文件夹名称与相对路径，默认
  全选、空选禁止确认。选中来源逐个重新检测，按需选择模式，再执行已有导入与封面截取，
  当前模型结束后才继续下一项。失败通知后继续独立来源；取消导入或关闭任一选择弹框清空
  剩余队列。队列只存 UI 临时草稿，不进入持久化配置（ADR-0087）。
- 导入在提交前把包内 `resources/left-keys` 与 `resources/right-keys` 下的旧键位名归一化到产品
  词汇表：`Alt.png` → `AltLeft.png`、`AltGr.png` → `AltRight.png`（ADR-0038）。这一步只作用在
  `ModelStore` 自己的 staging 上，因此用户选中的源目录始终是只读输入；改名不改变文件数与字节数，
  `ModelImportProgress` 的计数仍然真实。canonical 文件已存在时保留它、旧名文件原样留下，不猜
  作者意图。Mver 转换路径不做这一步——它的输出已经按产品词汇表命名。
- 第二种来源是 BongoCatMver 模型（ADR-0037），同样按内容识别，且需要两条独立证据：根
  `config.json` 能解析成 legacy 的 section 形状，且它命名的模式里至少有一个在
  `<资源根>/<模式>/cat_model/` 下恰好带一个 `.model3.json`。缺任一条就回退到普通包导入并
  由那条路径报错，检测本身不报错。
- 解析 legacy `config.json` 的严格程度必须与它自己的读取端一致：该应用用 JsonCpp
  `CharReaderBuilder` 读这个文件，而它的默认设置含 `allowComments`，所以模型作者用 `//` 或
  `/* */` 注释标注键位表是格式本身接受的内容，不是损坏。因此读取前先剔除字符串字面量之外的
  注释（字符串里的 `/` 是数据，`\"` 不结束字面量），再做严格 JSON 解析。放宽只到注释为止：
  注释移除不能把不是 config 的文件变成 config，也不能破坏多字节字符——否则检测又会静默回退，
  用户拿到的仍是「模型包无效」这种与模型无关的解释。
- 普通包的模式在 staging 复制、键名归一化和第二次 `PreparedModel` 校验之后、原子 rename
  之前判定：任一手出现手柄专用键名（`DPad*`、`*Trigger*`、`South/East/West/North`、
  `Start/Select` 等）判 `gamepad`；否则有 `right-keys` 判 `keyboard`；否则有 `left-keys` 判
  `standard`；两类都没有则以 `InvalidPackage` 拒绝。该结果由 store API 返回并写入 config，
  不在 UI 每次渲染时重新扫描。手工复制进 store 的异常目录若没有 metadata，只有在仍能通过
  同一资源判定时才临时投影模式；无效目录不显示模式 Badge。
- 一个 Mver 源产出**多个** BongoCat 模型：每种输入模式各自转换成一个包，各自分配随机 UUID
  v4 存储键与元数据记录，因此三种模式是模型列表里三个可独立启用/改名/删除的条目。每个转换
  模型把所选 legacy source section 的模式写入 `model.imported_models[].input_mode`；模式事实来自
  source section，不从转换后目录形状或标题反推。每个模式独立提交——某个模式的键位图损坏不
  影响已转换成功的模式，与"这几种模式彼此独立"的事实一致。
- 转换只把合成后的包写进 `ModelStore` 自己的 staging，并与目录复制共用同一个 `PreparedModel`
  校验与单次 `rename` 提交尾部，因此不可能绕过包校验，也不存在第二个临时位置。
- 键位图合成是"最小画布上的 Porter-Duff over"：画布取两层较小的宽高、两层锚在原点，因此过大
  的一层被裁切而非缩放；模式没有 `keyboard/` 图集时按字节安装 paw 图而不合成；某个绑定缺 paw
  或配套键帽时只跳过该绑定。输出文件名沿用产品自己的词汇表——键盘键是 `bongocat-live2d-render` 从
  HID usage 解析出的名字，手柄键是 `GamepadButton::key_image_name`（ADR-0070）；`gamepad` 的键位表用
  历史 XInput 按钮序号（这是 Mver 资源词表，不是当前手柄 backend API），映射到产品自己的十六个按钮
  名：0–3 面部键、4/5 肩键、6/7 模拟扳机、8/9 菜单键、10/11 摇杆键、12–15 方向键；无法命名的控制码
  不产出图片也不报错。
- 合成图按 lossless 方式重编码（`oxipng`，只开库入口）：位深/颜色类型/调色板/灰度缩减保持解码
  后像素不变，`optimize_alpha` 只改写全透明像素的颜色通道。有损量化库因许可证（GPL）被排除；
  Zopfli 后端实测多 5% 体积换 15 倍时间，不采用。重编码失败写回普通编码结果，不让转换失败。
- 转换逐字节复制模式的 Live2D 包，唯一例外是 motion 条目里指向源中不存在文件的 `Sound`
  引用：以「源实际携带的文件集合」判定悬空，丢弃该 `Sound` 键，其余内容保持不变。这沿用上文
  「少一张键位图不等于这个模型不可用」的决定——从 Cubism 官方示例包改装的模型会留下示例的
  `Sound` 名，而 Mver 实际从自己的每模式音效列表播放，丢掉这个名字不损失任何东西，保留它则让
  整个模式过不了包校验。**只丢弃「缺失」的引用**：无法规范化的引用（越出包根、绝对路径）保持
  原样交由包校验报错，不因为转换而悄悄抹掉一条路径安全发现。没有悬空引用时 entry 逐字节不变，
  因此转换不会顺手重写第三方模型文件。
- Mver 源的检测与转换只在 settings service worker 执行，UI executor 不做阻塞文件或模型解析；
  跨模型进度在应用层折叠（累计已完成模型的文件数与字节数、stage 取最大值），因此用户看到的是
  不倒退且终值等于各模型总和的一条序列，而不是卡在第一个模型的终值。标题为
  「用户标题 · 本地化模式名」，模式名在截断之后拼接，长来源名不能挤掉三个模型之间唯一的区别。
  诊断上只新增 store 码 `SourceConversionFailed`（映射到既有
  `ModelImportSourceUnsupported`），没有新增用户可见错误码。
- 模型包在反序列化或图片解码前执行 JSON 字节/深度、单文件/整包字节、文件数、目录深度
  和纹理尺寸上限。model ID、资源路径、model3 数组索引、任意 JSON bytes 和 PNG header/
  dimensions 具有可收缩 property contract；接受的资源路径必须规范化为幂等、相对且只含
  normal component 的包内引用，任何随机输入不得 panic、越界索引或绕过分配上限。
- model ID 是跨 Windows/macOS 可移植的 ASCII store key：禁止前导/尾随点、路径分隔符及
  Windows 保留设备 stem（含带扩展名的 `CON`、`PRN`、`AUX`、`NUL`、`COM1..9`、
  `LPT1..9`），不得让同一 installed identity 在目标平台解析为设备或隐藏路径。
- 任意外部目录只能产生待导入的 `PreparedModel`；只有当前环境 `ModelStore` 完成复制、复验和
  原子提交后签发的 `InstalledModel` 才能进入 runtime 激活 command。
- 应用装配时打开并持有只读 `PresetModelCatalog`；设置与模型管理只消费预置目录和当前
  环境 `ModelStore` 的合并目录，不在 UI executor 临时扫描或解析模型文件。
- installed 目录扫描逐条目降级：`ModelStore::list` 只在 store 根目录本身不可读或 writer
  lock 竞争时失败，单个条目绝不使整表不可用。文件管理器与操作系统元数据（`.DS_Store`、
  `.localized`、`Thumbs.db`、`desktop.ini`、AppleDouble `._*`）按文件名忽略，既不计入
  目录也不计入诊断；其余不是「自有模型目录」的条目（非常规目录、符号链接、非 UTF-8 名称、
  非可移植 `model_id` 的目录名）静默跳过并计入 `InstalledModelCatalog::skipped_entries`。
  带合法 `model_id` 但包校验失败的目录仍签发 `Invalid` 条目，保持可见。过滤完全在 store
  内部完成：`skipped_entries` 不进入 settings snapshot，也不产生任何用户可见文案或无障
  碍输出，用户只看到可用的模型集合；符号链接始终不被跟随。
- 标准预置模型 `standard` 是始终可用的默认回退：目录身份 `(origin, model_id)` 在数据结构
  上区分预置模型与用户导入的自定义模型，所有自定义模型不可用时仍能回退到 `standard`。
- 应用启动时执行模型恢复：优先激活配置中完整的 `model.selected_model: { id, source }`；该模型缺失或
  不可用时记录匿名回退事件、把 `standard` 内置模型持久化为修正后的选择并激活它，恢复失败不阻塞启动。
  未配置选择时同样默认激活 `standard`。启动还会在 operational 状态下清理指向已不存在模型目录的
  `model.imported_models` 元数据记录；
  目录存在但内容无效的记录保留，由合并目录的稳定诊断码呈现。启动期清理失败的记录留待
  下次启动重试，不影响其他模型或应用整体。
- 模型导入 command 携带标题与文件选择来源（文件夹选择器选中的目录，或设置窗口拖入的单个目录）；
  标题只是显示名称，不参与身份——settings service worker 在导入前用随机 UUID v4（`uuid 1.28.0`，
  精确 pin）生成当前 store 内唯一的可移植存储 ID，因此重复导入同一目录不会覆盖已有模型，
  显示名称可以随时编辑，用户也无需发明任何 ID。导入成功后把标题和模式写入 `model.imported_models`
  元数据：Mver 写入实际选中的 source mode；普通包在 staging 通过 `left-keys`/`right-keys` 资源
  判定为 `standard`/`keyboard`/`gamepad`，判定失败直接拒绝导入，不写入 store 或 config。标题
  取导入 command 携带的值，页面在选中来源时按文件夹自身的名字预填，导入后可在模型卡片里
  改名；空白值依次降级为该名字和模型 ID，超长标题截断到元数据上限；元数据提交失败按导入
  失败报告且已导入目录保留。改名只更新 `title`，保留 `input_mode`；删除模型在 store 删除成功
  后同步移除对应元数据记录。
- 模型目录身份是 `{ id, source }`。同一 `id` 的 built-in 与 imported 条目都保留，
  后续选择 command 必须携带 source，不得以静默覆盖解决冲突。Models 页面的顺序由
  `Application::model_catalog` 一处决定，分两半：built-in 在前，按 `MverInputMode::ALL` 的
  模式顺序（标准 → 键盘 → 手柄，不是 id 字母序——三个 id 的字母序恰好是它的倒序）；
  imported 在后，按 `config.model.imported_models` 的记录位置，也就是导入顺序，因此新导入的
  模型落在页面末尾且此后不再移动。没有元数据记录、只存在于 store 根目录的包排在该半区末尾并
  按 id 排序；`id` 在两半区都出现时 built-in 一定在前，因为整个 built-in 半区都排在前面。
- 模型改名与换封面对两个 source 完全一致（见 ADR-0047）。`imported_models[].title` 与
  `built_in_models[].title` 是可编辑显示名；imported 记录还保存导入时确定的 `input_mode`，
  built-in 模式由稳定 built-in id 派生。封面在 imported source 上是包内文件
  `resources/cover.png`，在 built-in source 上是用户侧的
  `<data>/model-overrides/<id>/resources/cover.png`（app 包不可写，见 ADR-0047 决策 2），两边都由
  `bongocat-model` 的 `package_cover_path` 推出布局，分别由 `bongocat-model-store` 的
  `ModelStore::replace_cover` 与 `PresetCoverStore::replace_cover` 做同目录原子替换。导入成功后，每个新导入模型的封面会被换成
  **该模型自己渲染的一帧**（见 ADR-0055）：settings worker 只把模型与它在协议里的身份排队，
  GPUI 线程在永不显示的原生窗口里渲染、读回、裁切并编码，再经 `ReplaceModelCover` 写回同一位置，
  因此转换输出的占位封面只在捕获失败时保留。预置模型只多一件事是禁止的：删除。它的包永远是
  product files，改名与封面只是用户侧的记录，包本身从不被写入。
- settings 快照把页面需要、但不属于配置的模型事实一并投影：每个模型条目携带 `input_mode`、自己的
  包目录与包内封面路径（包内没有封面时为 `None`），页面因此只显示模型自己的图、显示已解析的
  模式并可直接打开模型文件夹，而不自行推导任何路径或扫描资源目录。模式 Badge 是展示元数据，
  不在 snapshot 层改变 runtime 输入绑定。
- 模型选择 command 携带完整复合身份。应用先校验并加载候选，再以 expected revision
  持久化选择并启动 runtime/renderer 两阶段提交；候选被拒绝时 runtime 保留旧模型，应用
  使用刚取得的 config revision 原子恢复旧选择。配置写入失败时不得发送激活 command。
- 合并目录通过强类型 settings snapshot 投影来源、可用状态、资源计数和稳定诊断码；无效
  模型继续可见，但用户路径、底层 I/O 文本和模型内容不得进入 UI snapshot 或日志。
- 模型导入 command 只由 settings service worker 执行复制和复验；成功后刷新合并目录，但
  不隐式激活模型或修改选择配置。失败只返回稳定、
  可操作且不含用户路径的导入错误码。settings snapshot revision 同时观察 runtime 变化并为
  catalog-only 变化递增，禁止返回内容已变但 revision 未变的快照。settings client 为每次导入
  分配跨 clone 单调递增的强类型 operation ID；operation 只公开 prepare/copy/validate/commit
  stage、已复制文件数和字节数，不携带用户路径，并通过共享原子取消令牌在 service worker
  阻塞于分块复制时仍可取消。cancel 在原子 rename 提交前生效并清理 staging，
  final result 携带同一 operation ID；后续 Models 页面只消费该契约，不自行执行文件 I/O。
- 模型来源进入设置 UI 有两个等价入口：原生文件夹选择器 `pick_model_folder`，以及设置窗口根视图
  接收的 GPUI `ExternalPaths` 文件拖放。两平台的选择器都用 `rfd 0.17.2` 的 `pick_folder`（macOS
  `AsyncFileDialog`，Windows `FileDialog`）。macOS 只在 AppKit 主线程且已有窗口可作为 sheet parent
  时创建 `AsyncFileDialog`，缺少 sheet parent 时返回 `BackendUnavailable`，不回退同步 `runModal`；
  Windows 在专用 worker 的 STA 中调用 `FileDialog`。两平台都只向上返回 `Selected(PathBuf)` /
  `Cancelled` 和稳定无路径错误码，Rust 侧重新检查绝对、存在与类型（必须是目录）并 canonicalize；
  选择层不判定所选目录里是不是可用的模型包，真正的包解析/复制仍只由 settings worker 执行。
  `rfd` 将取消与后端失败都表示为 `None`，当前 adapter 按取消处理；对话框取消不是错误，错误不得
  携带系统文本或用户路径。
- 文件拖放是窗口级手势：根视图和临时蒙层都注册 `ExternalPaths` 的 drag/drop handler，另由
  paint-phase 的 window listener 接收 `FileDropEvent::Exited`，因此指针已经移出 viewport 时也能立即
  清理蒙层。一次只接受一个路径；多选在蒙层阶段显示拒绝状态，松手后只产生稳定的
  `ModelImportDropInvalid` 通知。单路径若不是目录、已不存在或无法 canonicalize，则由后台复验拒绝并
  通过同一稳定错误码报告。拖入路径先由 `bongocat-platform::validate_model_folder` 在 background
  executor 复验并 canonicalize，再进入既有 `InspectModelSource`、转换选择、导入、取消和封面截取
  流程；UI executor 不遍历、复制或解析模型文件。
- 剪贴板 adapter 通过私有 `arboard 3.6.1` 边界只接受最多 1 MiB、无内嵌 NUL 的纯文本；无文本
  返回空选项，过大、无效、拒绝或系统故障只返回稳定匿名错误，绝不记录文本。macOS 调用必须
  在 AppKit 主线程和 autorelease pool 内，Windows 的打开、写入和关闭由 `arboard` 的 RAII
  guard 在同一线程完成。依赖类型、系统错误和剪贴板内容都不离开 adapter；底层读取在项目
  大小校验前可能已物化系统提供的完整文本，这是当前第三方文本 API 的已知边界。
- Models 页面在 GPUI Entity 中只保存视图状态——导入草稿（来源目录、由来源名派生的标题、导入状态
  与本次导入的 baseline，运行中的 operation monitor 就在该状态里）、删除确认、编辑草稿、每行的
  焦点句柄，以及文件拖入期间的临时 `Ready`/`Busy`/`InvalidSelection` 蒙层状态——不持有任何路径文案：
  导入卡片只显示匿名的 choosing/validating-source/importing/capturing 步骤；`validating-source` 是文件夹
  选择器与拖放在取得路径后共用的“读取模型文件夹”阶段，不进入 snapshot、状态文案或日志。导入进行中以
  100 ms UI timer 重新渲染卡片，读的只有 operation ID 与取消状态（不读文件数/字节数），cancel 直接
  设置共享原子令牌；失败与取消都回到上传提示并只经 `Notification` 报告，不提供页面内 retry。GPUI
  executor 不遍历、解析或复制模型文件，成功只刷新 catalog，不隐式切换 active model。
- Models 卡片的模式信息只来自 `SettingsModelEntry.input_mode`：固定 GPUI Kit `Badge` 作为封面右上角的
  覆盖层容器，承载无图标的中性 `secondary` `Tag`；三种模式使用相同的主题底色，文字在两种语言中始终可见。
  它不创建新行，不加入 Tab 顺序，也不在 UI 线程重新扫描资源。`Badge` 的上游 primitive 本身不承载文字，
  因此可见 `Tag` 才是模式标签。模式 Badge 是配置/来源类别的展示，不改变 renderer 或 runtime 的输入绑定。
- 模型删除 command 同样携带 `(origin, model_id)`；preset 永不可删。installed 模型始终可删，
  包括当前 runtime active 或配置所选的那个：删除前先按同一 typed selection 路径切回标准预置，
  切换失败即中止删除，绝不在 runtime 仍持有该包时移除文件。删除本身仍以 rename 后删除事务退休；
  同 ID preset 不得阻止删除 installed 副本。成功刷新 catalog，并把回退后的选择一并反映到快照。
- 更新的 manifest 获取、版本比较、下载、验签、安装与重启由 `cargo-packager-updater 0.2.3` 承担；
  `bongocat-update` 只保留 BongoCat 侧策略与诊断契约，不自行实现传输或替换层。信任模型为
  **detached minisign 签名**：发行载荷必须由发布私钥签名，客户端以编译进构建的公钥校验，
  私钥不得进入源码、产物或配置。签名端与打包端是同一个 crate（`cargo_packager::sign`），
  因此签名器与验签器不会各自演进。ADR-0021、ADR-0022、ADR-0025 与 ADR-0026 定义的 detached
  清单签名、manifest v1 schema、单调 `release_sequence` 防降级与旧自研 manifest scheduler 已由 ADR-0029 取代；
  ADR-0029 的库选择与 zipsign 归档内嵌签名模型已由 ADR-0034 取代，均不再有效。
- 更新源由不可变 `ReleaseConfiguration` 描述：发行仓库、构建期 channel、target triple、二进制名与
  macOS bundle 名全部是编译期常量，任何用户配置、CLI 或运行时输入都不能改变它们。Development
  构建的 channel 不允许联网或安装，`check` 与 `install` 在发出任何请求前即失败关闭；Production
  构建从公开发行渠道更新。更新 channel 按环境隔离是 `AGENTS.md` §10 的约束，独立于各 ADR。
- 签名公钥缺失时失败关闭：应用公钥以 `release-trust/app.pub` 为版本化事实来源，并由
  `RELEASE_SIGNING_KEY` 在编译期嵌入（key ID `DF5E2C9D255DD85E`）；插件公钥独立位于
  `release-trust/plugin.pub`，由 `PLUGIN_RELEASE_SIGNING_KEY` 编译期嵌入。运行时绝不从
  可写配置路径读取公钥。应用公钥缺失、空串或纯空白时 runtime 在发出任何请求前即返回
  `update_signature_key_missing`，绝不静默接受未签名载荷。`UpdateRuntime::is_available()` 仅在
  production channel 与有效公钥同时具备时为真，系统菜单据此决定是否在托盘根中创建「检查更新」入口；该
  门禁产出的是稳定、无路径的错误码，而不是库错误。
- 发行清单是**一份共享 manifest**（`latest.json`），形状为库的 *static* 形状：顶层 `version`、
  可选的 `notes` 加一个 `platforms` 映射，键为 `<os>-<arch>`，每项含 `url`、`signature`、`format`；
  runtime 从 `releases/latest/download/latest.json` 读取。平台键拼写必须与库一致（`macos` 而非
  `darwin`，`aarch64` 而非 `arm64`）。`crates/bongocat-packaging` 每个 target 写一份 fragment
  （`<os>-<arch>.json`，文件名即平台键），发布前由同一个工具的 `--merge-manifests` 合并成共享
  manifest——manifest 的形状与资产名由一处拥有，工作流只调用工具。发布漏掉某个平台键时，
  runtime 命中 `update_no_matching_asset`。`notes` 是发布说明，由 `--release-notes <file>` 写入，
  上限 32 KiB，超长在字符边界截断并追加可见标记；它随同一次请求到达客户端，不需要第二次网络调用。
  说明的内容不是两次 tag 之间的提交摘要，而是该版本在双语 changelog 里的条目：发布工作流先用
  `--extract-release-notes <file>` 从 `CHANGELOG.md` 与 `CHANGELOG.zh-CN.md` 各取出产品版本对应的
  同一条目，按「英文正文 → `---` → 中文正文」合成一份文件，再把这一份同时喂给 manifest 与
  `gh release create --notes-file`，所以发布页和更新窗口渲染的是同一段文本。条目按 Markdown 二级
  标题匹配而不是按版本号搜索文本，因此正文里提到的版本、`###` 子标题和围栏代码块里的示例都不会
  被误当条目；版本在 changelog 里没有条目时提取直接失败，而不是发出一份描述别的版本的说明。

- 更新载荷：macOS 为已完成的 `.app` 打包成的 `BongoCat-<version>-<arch>.app.tar.gz`，
  架构段是 `aarch64` / `x64`（归档根必须是 `BongoCat.app/`，库会丢弃根条目再装到 bundle 路径）；
  Windows 复用已发布的 NSIS 安装器 `BongoCat_<version>_x64.exe`。载荷名不带 target triple：
  该文件只可能出现在它所属的那个平台上，重复平台后缀对读者和 updater 都没有信息量，而扩展名
  已经足以区分它和 Windows 安装器。`.dmg` 不是更新载荷——它是人工安装路径。
  签名是打包流程的最后一步：minisign 签名覆盖发布时的确切字节，签名后不得改名、重压缩或 strip。
- 传输与安装由库承担，启用 Rustls 与 HTTPS；库的 `reqwest` 后端不启用。安装位置：macOS 由库从
  运行中的可执行文件推导其所属 `.app` 并整包替换；Windows 由库运行下载到的安装器
  （`install_mode = Quiet` → NSIS `/S` 静默、`/R` 重启）后自行退出进程，因此
  `UpdateOutcome::Installed` 只在 macOS 可观测。安装根为 `$LOCALAPPDATA\Programs\BongoCat`，
  用户可写，不需要提权。
- 库的错误、配置与平台类型不得扩散为项目公共 API。`cargo_packager_updater::Error` 在
  `bongocat-update` 边界内映射为 14 个稳定错误码，未识别的变体降级为 `update_internal_failed`；
  诊断导出只消费这些码与匿名聚合计数，不含任何库类型或动态平台文本。
- 打包入口 `crates/bongocat-packaging` 产出并签名更新资产：每个 target 的载荷、其 `.sig` 与
  manifest fragment；发布前再用同一个工具的 `--merge-manifests` 把 fragment 合并成共享
  `latest.json`。签名密钥通过 `SIGNING_PRIVATE_KEY` 注入，未设置即跳过签名（本地构建）；
  release workflow 反过来断言发布构建一定签过名，未配置密钥时直接失败，而不是发出一批无人能
  更新的产物。
- 更新管线由 `bongocat-app::ApplicationUpdateService` 独占：一条独立线程持有 `UpdateRuntime`，
  是唯一触碰网络、下载与安装的组件。它**不复用设置服务循环**——设置循环是串行阻塞的，一次百 MB
  级传输会让所有设置读写排队。命令通道有界且非阻塞；状态经 `UpdateStateHandle` 覆盖发布，窗口
  按 250 ms 轮询，因此窗口关闭、隐藏或渲染慢都不会反压 worker。**操作属于 worker，不属于窗口**，
  所以关闭窗口不取消任何操作。
- 更新窗口（`bongocat-ui::update_window`）是单例，入口是系统菜单「检查更新」与设置页 About。
  它渲染 `Unavailable` / `Idle` / `Checking` / `UpToDate` / `Available` / `Downloading` /
  `Verifying` / `Installing` / `Installed` / `Failed` 十种状态。**`Downloading` / `Verifying` /
  `Installing` 三段可观测靠拆分库调用实现**：runtime 用 `download_extended` + `install` 两次调用，
  因为库的 `download_and_install` 把验签与安装合成一次调用。失败带明确的 stage，下载阶段的错误
  再按 code 区分为传输失败与验签失败。
- **更新窗口按内容定高，下限 `WINDOW_MIN_HEIGHT`、上限 `WINDOW_MAX_HEIGHT`（与改版前同一高度）**：
  十个状态里有一半只渲染一行文字，固定 460px 会让窗口大半是空的。测量的间距与内边距都取自该帧
  自身的 bounds，不写死常量，调整 `p_4` 或 gap 不会让窗口高度与内容脱钩。**窗口测量在窗口过矮时
  仍然准确**：内容列 `flex_shrink_0` 不收缩、空隙塌成 0，所以两处 gap 都还是那两处 gap，于是
  「先跳到上限再回落」的两步收敛变成一步到位。**说明区（`notes`）按内容取高、以常量封顶**，
  这是测量能收敛的前提：若让它跟着窗口长，窗口变高 → 说明区变高 → 窗口再变高会互相喂给。
  平台会把内容高度取整到整像素，所以「已经在目标高度」允许半像素误差，否则窗口会每帧重问一个
  平台给不出的高度。
- **更新窗口不允许拖拽边缘改变尺寸**（`is_resizable: false`，macOS 去掉
  `NSWindowStyleMaskResizable`、Windows 去掉 `WS_THICKFRAME`/`WS_MAXIMIZEBOX`）：窗口高度就是
  内容高度，允许拖拽等于让用户选一个下一次状态变化就会撤销的高度。窗口没有 resize 手柄，因此
  也不需要「用户拖过就接管高度」这条分支。
- **开窗时先按内容定高并画完，再显示**：内容定高只能在布局后才知道，而窗口未显示时拿不到帧
  （macOS 只为「遮挡状态判定为在屏幕上」的窗口跑 display link，也就是只发帧给它），所以等待
  「已经画对了再显示」会死等。做法是隐藏状态下手动布局一次测出目标高度，`resize` 之后再排一个
  foreground executor 任务把新高度同步回来、重画并 `activate_window`。应用 resize 本身也是同一
  个 executor 上的任务，因此后排的任务一定排在它后面——靠顺序保证，不轮询也不超时。
- 更新内容（`notes`）来自 manifest，是不可信输入。渲染交给 `gpui-kit` 的 `TextView`
  （CommonMark + GFM，含删除线、任务列表与表格），`bongocat-ui::update_markdown` 只持有策略，
  通过 `MarkdownExtensions` 插件在 `gpui-kit` 自己的节点处理之前**认领**（claim）节点：
  `NoRemoteImage` 认领 `Node::Image` 与 `Node::ImageReference` 并只显示 alt 文本，
  `LiteralHtml` 在 inline 与 block 两个位置各注册一次、认领 `Node::Html` 并按字面文本显示，
  `RefusedLink` 认领目标未通过 HTTPS 检查的 `Node::Link` 并把标签降为普通文本。不存在可注入的
  markup 层；图片与 HTML 里的 URL 都不会成为请求。输入在解析前截断至 32 KiB，并把块容器标记数
  限在 512——每层 CommonMark 嵌套至少对应一个容器标记，因此该上限同时限定了树深，而 `TextView`
  按层递归遍历，树深即渲染栈深。链接引用（`[a][ref]`）的目标在 `gpui-kit` 内部才解析，
  `RefusedLink` 无法在此判定，仍由只接受 HTTPS 的平台 opener 兜底。ADR-0069 记录了这条依赖：
  插件先于内建处理被询问，一旦上游改变顺序，认领就不再是拒绝。
- 更新协议由 `bongocat-ui-protocol` 拥有，`bongocat-ui` 只负责窗口与展示策略；两者不依赖
  `bongocat-update`。`bongocat-app` 做穷尽映射（stage 与 14 个错误码），新增一项会让映射编译失败，
  直到它被赋予用户可见含义。
- 安装后是否需要重启进程是**平台事实**：macOS 由库整包替换 `.app`，运行中的进程此后执行已删除的
  文件（预设模型目录是惰性读盘的），因此安装成功后自动重启——先按 §5.3 的顺序完成产品 shutdown，
  再以**新进程**启动新构建；Windows 由安装器 `/R` 重启，`Installed` 在该平台不可观测。
  重启不用 `exec` 替换进程镜像：它不结束进程、PID 不变，而 shutdown 已移除托盘 `NSStatusItem`，
  替换后的镜像创建的 status item 不会被布局，菜单栏图标因此消失（ADR-0035 §5）。
- 自动检查由 GPUI 侧调度（开关与间隔只有设置服务读得到）：新配置的
  `updates.check_automatically` 默认为 `false`，不会在启动时主动检查；用户打开后，
  启动后等 10 秒首次检查，之后按 `updates.check_interval_hours` 等待下一次检查；该整小时字段默认 `24`、范围为
  `1..=8760`，并随当前 v1 配置持久化。调度器以最近一次实际派发为期限锚点，并以低成本设置轮询
  重新读取间隔，因此修改间隔会重排下一次期限（缩短后若已到期则立即检查）。发现可用更新且窗口未
  打开时打开更新窗口。关闭自动检查不会改写已保存间隔；手动检查不受该字段影响。
- 传输有 30 分钟上限：transport 自身无超时，不设界会让 worker 永久阻塞；取值覆盖整条载荷传输。
  下载**不支持取消**——库没有 abort 钩子，真取消只能自研下载与验签，而自研验证层已被 ADR-0029/0034
  删除，因此不提供取消按钮而不是提供一个假的。
- 真实更新签名公钥注入、真实发布链路验证与失败启动恢复仍未完成；在这些证据齐备前
  不得声称更新功能或 stable 发布完成。ADR-0034 记录了换实现新引入的能力损失（归档完整性校验、
  per-platform 资产匹配、公钥轮换窗）与待验证项；ADR-0035 记录了 worker、窗口、发布说明与
  "安装后协调 shutdown 而非安装前"这一处需要维护者复核的取舍。
- 日志不记录真实按键序列、剪贴板内容、用户路径、配置/模型正文、URL、密钥/凭据或动态 OS 错误文本。
- 匿名 diagnostics export 由 settings service 的强类型 command 触发（自 Diagnostics 页面移除后无 UI
  入口，只由隔离 smoke 与排障路径使用），在当前环境 logs 目录以同目录
  原子替换写出固定格式的 JSON。导出只包含稳定错误码、匿名聚合计数、模型来源计数和 revision；
  不包含模型 ID、用户路径、按键值、原始配置/事件内容、时间戳或动态平台错误文本。
- application 与 Cubism Core 共用一套 UTF-8 单行文本 writer：每条记录依次包含 UTC 时间、级别、
  module、闭合 stable code、固定人类可读 message 和经过转义/截断的允许上下文；不写 JSONL，也不接受
  动态 OS 错误或用户资源正文作为日志协议。application 按 UTC 日写
  `application-YYYY-MM-DD.log`，Core 写 `cubism-core-YYYY-MM-DD.log`；单个文件达到 1 MiB 后切分
  编号文件，两类日志合计最多 8 MiB/32 个文件。
- 当前 v1 `logging.level` 接受 `error`/`warn`/`info`/`debug`/`trace` 并默认 `info`；
  `logging.retention_days` 接受 `1..=30` 并默认 `7`。日志先按日切换、再按单文件大小轮转，不提供
  rotation mode 配置；设置变更后立即更新共享过滤/retention controller 并清理允许删除的旧文件。
  `error` 用于关键失败，`warn` 用于降级/fallback/可恢复异常，`info` 用于重要业务状态，
  `debug`/`trace` 用于低频开发诊断；逐输入、逐帧、下载进度与 temporary presentation unavailable
  不逐次记录。清理或写入失败只增加匿名 dropped/pruned 计数，不删除当前配置或模型数据。
- writer 初始化后同步创建环境隔离的运行标记；标记只含 v1 schema 与固定 phase：`running`、
  `shutting_down` 或 `panicked`。下一次启动将旧标记匿名分类为 forced/unknown、shutdown interrupted
  或 panic 后立刻覆盖为新的 `running`，避免重复恢复循环；只有 runtime、音频与配置相关 owner
  完成正常 shutdown 后才删除。process panic hook 使用非阻塞写入追加固定
  `application/panicked` 文本 code，不读取 payload、源码位置、backtrace 或用户路径；
  Development-only 隔离 smoke 必须以同一 release 可执行文件产生真实 `panic=abort`，验证日志脱敏、
  配置字节不变、重启分类和标记清理；默认产品 CLI/API 不暴露该测试入口。
- 匿名 diagnostics export 的摘要只读取 app-owned writer 和 Cubism Core 的匿名
  written/dropped/rotated/pruned/active-bytes/retained-files/retained-bytes 统计，并另输出二者
  retained-bytes/files 的饱和聚合，不读取或复制 Core message。可预览的
  application lifecycle 历史仅能按 ADR-0027 从已知 `.log` 文件严格提取闭合 code，再重写为不含
  原始时间戳/上下文的 `application-events.log`，与该摘要组成当前环境的私有 preview bundle；Core
  历史内容不属于该 bundle。

初始字段命名和数据分类见 `shared/config/contract.md`，环境和 Bundle ID 决策见 ADR-0008。

继续兼容：

```text
.model3.json  .moc3  .motion3.json  .exp3.json
.physics3.json  .pose3.json  .cdi3.json
texture_*.png  audio files
resources/left-keys  resources/right-keys
resources/background.png  resources/cover.png
```

新增 manifest 只能是可选元数据，不能破坏现有模型。

## 13. 测试、指标与可观测性

### 13.1 测试层级

- Rust 单元测试：reducer、输入映射、动画、配置、路径验证和模型语义。
- fixture：相同输入序列产生规范化状态快照。
- Cubism fixture：三个预置模型和异常/自定义样本的加载、动作、表情、物理和销毁。
- GPUI 测试：设置表单、命令、错误状态、键盘导航和窗口重建。
- 平台集成：窗口、输入、权限、显示器、托盘、启动项和单实例。
- renderer smoke/golden：非空帧、alpha、遮罩、blend 和资源语义。
- 性能/soak：启动、首帧、frame time、输入延迟、CPU/RSS/GPU 和 8 小时运行。
  macOS 定时 diagnostic preview 对每次 `NativeOverlay::draw` 调用记录有界的微秒样本，输出
  nearest-rank p50/p95/p99 与主线程完整循环错过下一 60 FPS deadline 的次数；采样不包括输入、
  runtime handoff 或 sleep，最多保留 4,096 个样本并显式报告溢出数。它是可复现的 renderer
  baseline 输入，不替代 Instruments、Metal System Trace 或跨设备发布验收。

### 13.2 输入不变量

- 每个 pressed key 最终由 KeyUp、状态校正或 Reset 释放。
- 队列压力不能静默丢 key/button edge。
- 重复 KeyDown 不破坏按压状态或边沿动画。
- 设备断开、锁屏和睡眠后 pressed set 为空。
- 鼠标移动合并不能阻塞键盘释放。
- gilrs adapter 的每 tick event 上限不能替代 backend 与高层 pending queue 上界；fork 的 bounded
  queue/epoch、overflow marker、authoritative reset 和 bounded stop/join acknowledgement 已有代码证据，但 WGI 焦点矩阵和双平台
  物理设备/长期证据仍未完成。backend context 启动后的最终诊断必须真实反映 gilrs shutdown 结果；不得
  因键鼠 callback 和 final Reset 成功而伪造 clean shutdown。

### 13.3 验收指标

- 60 FPS 时 p95 frame time <= 16.7 ms。
- input callback 到 runtime 接收 p95 目标 <= 2 ms。
- 正常压力测试 key/button edge 丢失计数为 0。
- 8 小时固定模型无持续内存增长或 GPU 资源泄漏。
- 所有线程在退出超时内完成 join，不依赖进程强杀。

Windows 使用 ETW/WPA、PresentMon、GPUView；macOS 使用 Instruments、Metal System Trace 和 os_signpost。基准记录硬件、系统、模型、DPI、FPS、样本和构建 commit。

## 14. Linux 策略

Linux 是后续能力，不是隐藏的首发任务：

- runtime、配置、模型和 UI 不使用 Windows/macOS 类型。
- GPUI 保持 X11/Wayland 构建路径，但首期 CI 不发布 Linux 安装包。
- X11 评估 XInput2；Wayland 全局输入受 compositor/portal 限制，不能承诺功能等价。
- Linux renderer、托盘、启动项和打包单独立项并建立能力矩阵。
- 不用轮询兼容层掩盖 Wayland 权限或协议缺失。

## 15. 风险与 Phase 0 退出条件

| 风险                         | 控制措施                         | 退出条件                          |
| ---------------------------- | -------------------------------- | --------------------------------- |
| GPUI pre-1.0                 | 精确 pin、UI 封装、升级隔离      | 双平台 UI/IME/主题 smoke 通过    |
| GPUI 与 overlay 生命周期冲突 | 最小平台原型                     | 两窗口反复开关并正常退出          |
| Rust Live2D 工作量过大       | Core/动作/物理/renderer spike    | 三个预置模型完成输入到绘制闭环    |
| 透明合成不稳定               | D3D11/Metal 截图和压力测试       | alpha、置顶、穿透双平台通过       |
| 输入仍卡键                   | Raw Input/CGEventTap + reconcile | #47 和生命周期矩阵无残留键        |
| gilrs backend 生命周期/队列  | 固定 fork、窄 adapter、发布门禁 | bounded overflow/reset、bounded stop/join、双平台物理矩阵通过 |
| Cubism 授权不明确            | 二进制/许可证清单                | 发布方式有书面结论                |
| 后续 Linux 不等价            | 单独能力矩阵                     | 不影响 Windows/macOS 首发         |

任一核心退出条件失败，先记录 ADR 并调整受影响的实现或发布目标，不能用产品代码、合成测试或编译结果掩盖 spike 失败。按 ADR-0011，未完成的外部证据不阻止无关模块的渐进实现，但持续阻塞对应功能声明和 stable 发布。

## 16. ADR 摘要

### ADR-001：单一 Rust 应用

Rust 同时承担 UI、业务、平台调用和渲染实现，所有模块在同一 workspace 内以强类型接口协作。

### ADR-002：GPUI 只用于设置 UI

GPUI 提供设置体验，但不成为 Live2D renderer 或实时状态所有者，以隔离 pre-1.0 风险。

### ADR-003：平台原生 Overlay Renderer

Windows 使用 D3D11，macOS 使用 Metal。模型窗口不嵌入 GPUI renderer。

### ADR-004：输入状态可校正

输入事件提供低延迟边沿，系统状态查询与生命周期 Reset 保证最终一致。任何 hook 库都不是唯一事实来源。

### ADR-005：Cubism 是唯一厂商 FFI 边界

允许调用官方 Cubism Core；BongoCat 业务不得进入 SDK bridge。

### ADR-006：首发不支持 Linux，但不封死 Linux

共享模块保持平台无关；Linux 的输入和窗口限制在后续能力矩阵中诚实处理。

### ADR-007：单一 Rust 运行环境

生产版本的 UI、运行时、平台服务和渲染器均属于同一 Rust 应用。历史版本只用于行为与资源对照。

### ADR-008：应用身份与存储环境隔离

Bundle ID 固定为 `com.ayangweb.bongo-cat`。Development 与 Production 使用相同数据结构和不同存储根，BongoCat 不读取旧配置。

### ADR-011：渐进实现与发布门禁分离

允许正式 Rust workspace 在外部证据补齐期间持续开发；Cubism 授权与分发、实机矩阵、更新签名和稳定性证据保持 stable 发布门禁。macOS Developer ID 签名、公证与 Windows Authenticode 不属于发布门禁。

### ADR-012：有序 Motion 音频服务

runtime 非阻塞发布强类型音效命令，独立 Rust worker 使用最小 rodio/FLAC feature 管理唯一 voice、错误恢复和 shutdown；音频失败不影响动作或渲染。

### ADR-013：启动项能力与环境隔离（已被 ADR-0043 取代）

Windows 当前用户 Run value 按 Development/Production 分名；macOS 13+ 只允许 Production
`.app` 使用 `SMAppService.mainAppService`，macOS 12 与 Development 明确报告不支持且不回退。

### ADR-043：启动项后端统一 auto-launch

macOS 12+ 使用 `auto-launch 0.6.0` LaunchAgent plist；Windows 启动项由 ADR-0095 的
当前用户交互式登录计划任务取代 HKCU Run，环境隔离保持；后端只产生 Enabled/Disabled，
`Stale`/`RequiresApproval`/`NotFound` 保留为契约变体。Windows stale 检测退役。

### ADR-051：开发构建不提供登录时启动

登录时启动只属于已发布的产品：开发构建的可执行文件是 Cargo 构建产物，注册项会在 `cargo build`
或清理 `target/` 后指向已过期或不存在的二进制。`bongocat-app` 因此按构建环境判定，开发构建直接汇报
`Unsupported(BuildEnvironment)` 且不触碰平台（读取与写入两个方向都答同一状态，写入是 no-op 而非
错误），设置里的启动项整行只在该构建不提供该能力时按统一样式禁用，并保留可见的 `unsupported_build` 文案说明原因。
取代 ADR-0043 中"Development 构建从此支持启动项"这一条决策，平台后端与环境隔离本身不变。

### ADR-021：签名更新 Manifest 信任边界（已被 ADR-0029 取代）

自研 manifest 验签、构建环境绑定与单调 sequence 防降级已退役，更新信任模型改为归档签名。
正文保留在 ADR-0021 中作为历史记录。

### ADR-022：更新 Manifest 传输 Envelope（已被 ADR-0029 取代）

携带固定 key ID 与 signature header 的 manifest envelope 随 ADR-0021 一并退役，传输改由更新库
承担。正文保留在 ADR-0022 中作为历史记录。

### ADR-029：第三方更新库边界（已被 ADR-0034 取代）

`bongocat-update` 只保留构建期 `ReleaseConfiguration`、环境 channel 门禁、签名公钥失败关闭与
匿名诊断契约；下载、校验、安装与重启全部交给第三方更新库。ADR-0021、ADR-0022、ADR-0025 与
ADR-0026 由本 ADR 取代。本 ADR 的库选择（`self_update 1.3.0`）与签名方案（zipsign 归档内嵌签名）
已由 ADR-0034 取代。正文保留在 ADR-0029 中作为历史记录。

### ADR-0036：模型导入的压缩包来源与解压边界（**已撤回**）

**该 ADR 已撤回（2026-09-22）**：压缩包来源、解压边界与 `SourceArchiveUnsupported` 稳定码连同
实现一并移除，`bongocat-model` 不再依赖 `zip`/`flate2`，`ModelPackageLimits` 不再有
`maximum_archive_bytes`。模型来源只有一种：由文件夹选择器或窗口拖放提供的文件夹。ADR 正文保留在
`docs/adr/0036-model-archive-import-boundary.md` 作为恢复该功能时的设计输入——**恢复前先与维护者确认**
（压缩包上传需要一组本次不做的新功能）。压缩包与第三方模型内容不进入仓库。

### ADR-0035：更新 worker、更新窗口与发布说明

更新管线由独立 worker 线程独占，窗口只消费它发布的状态；UI 拥有协议，app 做穷尽映射。三段可观测
（下载/校验/安装）靠把库的 `download_and_install` 拆成 `download_extended` + `install` 实现。发布说明
随共享 manifest 的 `notes` 一起发布（有界、无第二次请求）。安装后重启是平台事实：macOS 自动重启，
Windows 由安装器 `/R` 负责。明确不做下载取消。**记录一处与 §8.4 措辞不同的取舍**：shutdown 协调放在
安装完成之后、替换进程之前，理由见该 ADR。

### ADR-0034：Detached Minisign 更新信任模型

更新库改为 `cargo-packager-updater 0.2.3`，信任模型改为 detached minisign 签名。签名端与打包端
是同一个 crate（`cargo_packager::sign`），签名器与验签器不会各自演进。发行清单是一份共享
`latest.json`（库的 *static* 形状，含 `<os>-<arch>` 平台映射），由每个 target 的 fragment 合并
而成；macOS 载荷是根为 `BongoCat.app/` 的 `.app.tar.gz`，Windows 载荷复用已发布的 NSIS 安装器；
两者各附一个 `.sig`，签名是打包流程的最后一步。本 ADR 取代 ADR-0029 的更新库与签名部分，并记录
换实现新引入的能力损失（归档完整性校验、per-platform 资产匹配、公钥轮换窗）与待验证项。

### ADR-0030：先复用现有方案

新功能按现有代码、标准库、平台能力、已安装依赖、成熟第三方方案、最小自有实现的顺序选择。
只有现成方案无法满足已确认的边界，或引入成本明显高于自研时才自行实现；第三方类型和生命周期
仍受现有架构、安全与依赖规则约束。

### ADR-0031：托盘第三方库边界

macOS/Windows 托盘使用 `tray-icon 0.26.1`，菜单与右键弹出使用直接依赖的 `muda 0.21.2`；平台
adapter 负责加载 PNG、映射强类型 action、调用 hide/show，并从 overlay session 的真实
HWND/`NSView` 弹出与托盘共用的菜单树。第三方类型、句柄和错误不进入 runtime/UI 公共 API，Windows
固定 GUID 与双平台唯一 owner 由 ADR-0031 约束。

### ADR-0068：托盘与模型窗口右键菜单复用

托盘和模型窗口右键由同一个 `SystemMenu` owner 持有一个 popup 根、同一套菜单项、强类型 action 映射和
事件队列；菜单集中提供设置、模型窗口显隐/穿透/置顶/鼠标移入隐藏、可用的检查更新和退出。源码、版本、
重启和重复的缩放/透明度不进入原生菜单；菜单层级、析构顺序与平台实机验收门禁见 ADR-0068。

### ADR-0066：gilrs 手柄后端边界

Windows/macOS 手柄统一使用 `ayangweb/gilrs` 固定 commit，平台只保留强类型输入与 generation/axis
适配。BongoCat 不再维护 XInput/GameController backend；fork 已提供 bounded queue/epoch、authoritative
reset、macOS/WGI bounded stop/join 和 target-scoped compile guard，Windows WGI 焦点矩阵与双平台物理/
长期证据仍是完成门禁，相关修复不在产品层增加 workaround。

### ADR-0070：手柄按键图片词表与解析通道

手柄按钮与键盘键共用按键层通道，`KeyPress` 改为携带带标签的 `KeyIdentity`
（`Keyboard(hid_usage)` | `Gamepad(GamepadButton)`）。每个按钮的图片名等于 `GamepadButton` 变体名，
16 个按钮互不重名；预置 `gamepad` 模型已按该词表重命名，导入时由模型 store 把旧 backend 词表名
（`LeftTrigger2`/`LeftThumb`/`DPad*` 等）改写为产品名。手柄词表不提供运行时旧名候选，因为旧词表里
`LeftTrigger` 已经是肩键的名字；按钮左右手由模型自身的 `left-keys`/`right-keys` 目录决定，缺图按钮
保持惰性。

### ADR-023：Windows Per-User Installer

Windows 首发采用固定、可审计 NSIS per-user installer，不请求管理员权限或触及环境数据。原设计中的
「独立 Rust update helper 只接收已验证 artifact」已随 ADR-0029 作废：不再有独立 helper，替换由
更新库在进程内完成（Windows 上由库运行下载到的安装器），installer 权限、原子替换与 rollback 仍是
独立发布门禁。

### ADR-0066：任务导向的设置信息架构

设置侧边栏固定为七个业务分类（外观与语言、模型库、模型行为、模型窗口、输入与交互、快捷键、应用与系统）
加最后的关于入口；模型库与模型行为各自独立成页，键鼠/手柄、启动/更新/日志形成明确的二级分组。
About 仍是 Settings 中的普通页面，产品/软件信息、项目与反馈入口、日志目录和手动检查更新使用标准设置项；
不展示法律与隐私正文，日志路径不进入 snapshot。页面与分组标题进入搜索关键词，旧页面名作为搜索别名；不增加第三级导航、常用页或高级页。

## 17. 实施阶段

### Phase 0：风险验证和行为冻结

冻结参考行为和模型样本，定义全新配置命名与环境隔离契约；完成 GPUI + 独立 overlay、Cubism、输入可靠性、透明合成和许可证 spike。

### Phase 1：Rust 工程骨架

在 Phase 0 外部证据补齐期间渐进建立 Cargo workspace、CI、日志、配置最小实现、runtime 生命周期、GPUI 空设置窗口和双平台空 overlay；只提升已通过对应 contract 的模块。

### Phase 2：输入到 Live2D 最小闭环

加载标准模型，键鼠输入驱动参数/动作并绘制；Windows 完成 #47 校正，macOS 完成权限和 tap 恢复。

### Phase 3：产品 Runtime 与模型兼容

实现状态、动画、手柄、动作、表情、物理、音效和模型管理，并由 fixture 验证。

### Phase 4：GPUI 设置和配置存储

完成 design system、设置页、模型管理、快捷键、权限、诊断、环境隔离与当前 v1 schema。

### Phase 5：系统集成

完成托盘/菜单栏、启动项、单实例、更新、日志导出、签名和权限流程。

### Phase 6：稳定性与发布

完成性能基线、异常恢复、8 小时 soak、安装/升级/回滚和发布清单。达到门槛后完成发布切换。

### Notification-driven plugin output

The `push_output_v1` capability permits bounded, validated sequence-zero output
updates without a host request. The process reader wakes the service owner to
collect changed views and compose the HUD. macOS Input Source runs its native
notification loop on the plugin main thread, queries TIS on startup/resume and
source-change notifications only, and uses host ticks only for display expiry.
Windows has no notification with that reach — a switch inside the window the user
is already in notifies neither a `WinEvent` foreground hook nor a background
thread's Text Services sink — so Windows Input Source keeps reading on the host
tick. Other plugins retain their existing cadence.
