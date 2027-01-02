# Configuration Contract

状态：schema v1；JSON schema、Rust 类型与 fixtures 同步维护

## Schema generation

`config.schema.json` 与 `window-state.schema.json` 是由 `bongocat-config` 的 Rust 类型通过
`just schema` 离线生成的当前 v1 契约，不应手工编辑。配置类型变更后必须重新生成并通过
Rust schema drift test 与独立的 Draft 2020-12 fixture validator；产品运行时不加载或写入这些文件。
JSON Schema 负责结构和可表达的范围约束；模型 ID 的保留名规则、快捷键语义及其它跨字段不变量
以 Rust validator 为权威，Python companion 只补充可独立检查的模型 ID/control-character 规则。当前 canonical `$id` 分别为
`https://bongocat.dev/schemas/config-v1.json` 和
`https://ayangweb.com/bongocat/window-state-v1.schema.json`；它们是开发契约身份，不代表产品运行时网络请求。

## Naming

- JSON key 统一使用 `snake_case`，Rust 字段保持同名，不维护旧字段 alias。
- 名称描述当前产品语义，不沿用历史 UI 组件名、Pinia store 名或平台 API 名。
- 单位写入字段名：毫秒使用 `_ms`，小时使用 `_hours`，百分比使用 `_percent`，帧率使用 `_fps`。
- 布尔值使用可直接判断真假的语义名称，避免 `mode`、`behavior`、`enabled2` 等含糊字段。
- 路径不直接作为资源身份；模型使用由 BongoCat 生成的稳定 ID，并在模型索引中解析。

## Initial Shape

配置顶层按领域分区：

```text
schema_version
appearance
overlay
input
logging
model
shortcuts
system
updates
```

当前命名基线：

| Section       | Field                                 | Meaning                                |
| ------------- | ------------------------------------- | -------------------------------------- |
| `system`      | `show_taskbar_icon`                   | Windows 模型窗口任务栏按钮可见性，默认 `false` |
| `system`      | `show_dock_icon`                      | macOS 程序坞图标可见性，默认 `false`    |
| `system`      | `show_status_icon`                    | 托盘/菜单栏入口可见性                  |
| `updates`     | `check_automatically`                 | 自动检查更新，默认 `false`              |
| `updates`     | `check_interval_hours`                | 自动检查间隔小时数，`[1, 8760]`         |
| `appearance`  | `theme`                               | `system`、`light` 或 `dark`            |
| `appearance`  | `language`                            | UI locale                              |
| `overlay`     | `click_through`                       | 指针事件是否穿透                       |
| `overlay`     | `window_mode`                         | Windows 普通窗口模式，默认 `false`；macOS 不应用 |
| `overlay`     | `window_background_color`             | 窗口模式背景 RGB，三个 `0..=255` 字节，默认 `[0, 255, 0]` |
| `overlay`     | `hold_modifier_to_interact`           | 按住即临时恢复交互的**物理**修饰键：`left_control`、`left_shift`、`left_alt`、`left_meta`、对应 `right_*`，或为 `null`（默认，无键） |
| `overlay`     | `always_on_top`                       | 是否置顶                               |
| `overlay`     | `scale_percent`                       | 模型/窗口缩放百分比                    |
| `overlay`     | `opacity_percent`                     | 窗口不透明度百分比                     |
| `overlay`     | `maximum_fps`                         | overlay 最大帧率，`[15, 240]`          |
| `overlay`     | `corner_radius_percent`               | 窗口圆角百分比，`[0, 50]`              |
| `overlay`     | `hide_on_pointer_hover`               | 指针悬停在窗口上时隐藏内容并临时穿透   |
| `overlay`     | `hide_on_pointer_hover_delay_seconds` | 悬停隐藏前的等待秒数，`[0, 60]`        |
| `overlay`     | `hide_on_idle`                        | 长时间无操作时淡出内容并临时穿透，默认 `false` |
| `overlay`     | `hide_on_idle_delay_seconds`          | 无操作隐藏前的等待秒数，`[0, 600]`，默认 `10` |
| `overlay`     | `keep_inside_screen`                  | 保持在所有屏幕范围内，允许覆盖任务栏等区域 |
| `overlay`     | `window_tracking.enabled`             | 是否启用指定窗口跟随，默认 `false`（ADR-0101） |
| `overlay`     | `window_tracking.target_owner_name`   | 跟随目标应用名，最大 256 字节，默认 `null`；用于重启/重开回连 |
| `overlay`     | `window_tracking.target_window_title` | 跟随目标窗口标题，最大 512 字节，默认 `null`；用于区分同应用多窗口 |
| `overlay`     | `window_tracking.anchor`              | 锚点：`top_left`、`top_center`、`top_right`、`bottom_left`、`bottom_center`、`bottom_right`（默认） |
| `overlay`     | `window_tracking.offset_x`            | 相对锚点的水平偏移（逻辑像素；Windows 按 96-DPI 归一化），`[-4000, 4000]`，默认 `0` |
| `overlay`     | `window_tracking.offset_y`            | 相对锚点的垂直偏移（逻辑像素；Windows 按 96-DPI 归一化），`[-4000, 4000]`，默认 `0` |
| `overlay`     | `window_tracking.scale_with_window`   | 随目标窗口等比缩放模型窗口，默认 `true` |
| `overlay`     | `window_tracking.hide_when_target_unavailable` | 目标最小化/隐藏/关闭时自动隐藏模型窗口，默认 `true` |
| `input`       | `gamepad.stick_dead_zone`             | 左/右摇杆死区，`[0, 1)`                |
| `input`       | `gamepad.trigger_dead_zone`           | 扳机死区，`[0, 1)`                     |
| `input`       | `mouse.force_move`                    | 按相对位移累计指针位置，而不是读绝对光标位置；默认 `false` |
| `logging`     | `level`                               | 写入阈值：`error`、`warn`、`info`、`debug`、`trace` |
| `logging`     | `retention_days`                      | 日志保留天数，`[1, 30]`                |
| `model`       | `selected_model`                      | 当前模型完整身份：`{ id, source }`，或为 `null` |
| `model`       | `imported_models`                     | 用户导入模型的元数据列表（`id` + `title` + `input_mode`） |
| `model`       | `built_in_models`                     | 内置模型被改名后的元数据列表（`id` + `title`） |
| `model`       | `mirror`                              | 水平翻转模型                           |
| `model`       | `mirror_pointer_tracking_horizontal`   | 水平翻转指针跟随方向                   |
| `model`       | `mirror_pointer_tracking_vertical`     | 垂直翻转指针跟随方向，默认 `false`     |
| `model`       | `play_motion_audio`                   | 播放动作音效，默认 `false`             |
| `model`       | `ignore_keyboard`                     | 模型求值忽略键盘输入                   |
| `model`       | `ignore_gamepad`                      | 模型求值忽略手柄输入                   |
| `model`       | `show_all_pressed_keys`               | 每个按住的键各自画一张键位图并按按下顺序叠放，默认 `false` |
| `model`       | `random_behavior.mode`                | 无人操作时自动播放什么：`off`（默认）、`expressions`、`motions` 或 `motions_and_expressions` |
| `model`       | `random_behavior.interval_seconds`    | 随机播放间隔秒数，`[1, 3600]`          |
| `model`       | `gamepad_auto_switch.enabled`         | 手柄连接状态变化时是否自动切换模型，默认 `false` |
| `model`       | `gamepad_auto_switch.connected_model` | 连接手柄时自动切换的模型，`null` 表示上次使用的手柄模型 |
| `model`       | `gamepad_auto_switch.disconnected_model` | 断开手柄时自动切换的模型，`null` 表示上次使用的非手柄模型 |
| `model`       | `remember_last_expression`          | 模型是否回到该模型上次使用的表情，默认 `false` |
| `model`       | `allow_motion_overlap`             | 不同动作独立计时、按启动顺序叠加求值，默认 `false`，旧数据缺少字段时使用默认值 |
| `model`       | `toggle_repeated_expression`        | 再次触发当前正在显示的同一表情时关闭它，默认 `false` |
| `model`       | `last_expressions`                  | 每个模型各自记住的表情，模型身份为 `{ id, source }`，默认 `[]` |
| `model`       | `behavior_names`                     | 每个模型各自给动作和表情起的名字，模型身份为 `{ id, source }` 加 `behavior_id`，默认 `[]` |
| `model`       | `ignore_pointer`                      | 模型求值忽略指针位置                   |
| `shortcuts`   | `commands_enabled`                    | 应用快捷键是否进入平台匹配表，默认 `true` |
| `shortcuts`   | `command_bindings`                    | 应用 command 到快捷键绑定              |
| `shortcuts`   | `model_behaviors_enabled`             | 模型动作/表情绑定是否进入平台匹配表     |
| `shortcuts`   | `model_behavior_bindings`             | 模型动作/表情绑定，模型身份为 `{ id, source }` |

`model.mirror_pointer_tracking_horizontal` 和 `model.mirror_pointer_tracking_vertical` 是两条互相独立的
修正，默认都是 `false`。水平项反转指针的 X 与 Z 产品参数（Z 是同一水平扫视的另一个方向），垂直项
只反转 Y 产品参数。分成两个字段而不是一个枚举，是因为「左右相反」和「上下相反」是可以同时出现、
也可以只出现其一的两种不同故障：把方向编码成一个枚举会让「水平翻转 + 垂直翻转」不可表达，或被迫
引入第三种取值去表示两个独立开关的组合。

`model.ignore_keyboard` 和 `model.ignore_gamepad` 默认均为 `false`。它们只过滤输入到当前模型的
投影：键盘门禁移除键盘键图和手部贡献，手柄门禁移除手柄按钮、手部、摇杆和扳机贡献；原始采集、
pressed state、释放校正、设备生命周期 Reset、诊断以及独立快捷键注册不受影响。解除门禁后仍由
同一可靠输入状态继续处理释放，不能通过过滤路径制造卡键。

`model.toggle_repeated_expression` 默认 `false`。表情一旦应用就保持到被替换，因此重复触发同一表情
一直是空操作；打开后它变成「关掉它」——按当前正在显示的那张脸等于回到模型自己的默认表情，而默认
表情在切换模型之外没有别的入口。该字段带 `#[serde(default)]`：旧文档没有这个键，读出来是 `false`
（保持既有行为），而不是被严格 v1 入口拒绝后走「最新有效备份 → 默认配置」恢复流程。

它是独立的开关而不是 `model.remember_last_expression` 的一个取值：两者回答不同问题——一个是模型
从哪里开始，另一个是重复触发时做什么。关闭动作不写 `model.last_expressions`：记住一个刚被关掉的
表情会让它在下次启动时以「用户选过」的名义回来。随机播放走 renderer 而不是 command 队列，因此
永远不参与这个开关。

`model.behavior_names` 是**每个模型每个行为一行**的名字列表，默认 `[]`，字段带 `#[serde(default)]`：
旧文档没有这个键时按「没有起过名字」加载，而不是被严格 v1 入口拒绝后走恢复流程。

行的身份是 `model` 加 `behavior_id`，与快捷键绑定、随机播放勾选同一套拼法，因此同一个行为在整份
配置里只有一种写法。名字是行自己的显示文本，所以会被 trim、丢弃控制字符并限长 64 个字符；空白名字
不会被存下来——清空字段是「回到编号名称」，是一次删除而不是一个名字。一个模型的一个行为最多一行，
两行会让标签取决于解析顺序。

模型被删除时它的名字跟着一起删除；内置模型与导入模型同名时保留内置那一行，因为那指的是另一个模型。

`model.show_all_pressed_keys` 默认 `false`，即兼容模式：同一只手只画最后按下且仍有效的那个键的
键位图。打开后每个仍按住的键各自保留一张键位图，按下顺序从旧到新排列，渲染器按该顺序绘制，
因此最后按下的键显示在最上层。两个输入族共用这一层，所以该开关同样覆盖手柄按钮。

它**只改变画几张图以及叠放顺序**，不改变哪些控件处于按下状态，也不改变爪部反馈：只要有任意一个
绑定到该手的键仍然按住，对应的 `CatParamLeftHandDown`/`CatParamRightHandDown` 就是 true。判定顺序是
「按下时间 + 可靠输入队列的 sequence」，两者共同构成一个全序：单调时钟是毫秒精度，快速连击完全可能
落在同一毫秒内，只有 sequence 能把它们分开。

按键层有固定容量（`bongocat_render::KeyPressSet::CAPACITY`，64）。设备报告的按键数超过该上限时
丢最早按下的那几个，而不是丢用户此刻正按着的——堆叠的底部是历史，顶层才是用户正在看的。释放仍然只
由可靠的 KeyUp、状态校正或 Reset 触发，经过的时间不构成释放。

该字段带 `#[serde(default)]`，是 `ModelConfig` 里唯一一个带默认值的字段：v1 解析入口是严格的，
字段缺失即解析失败，因此没有它的话，任何在该字段加入之前写下的 `config.json` 都会走进
「最新有效备份 → 默认配置」的恢复流程并丢掉用户设置。缺少该字段的旧文档按兼容模式加载，
不视为一次新的开启。完整通路见 ADR-0079。

首次启动创建当前 v1 配置时，`overlay.click_through` 默认为 `false`。用户后续通过
typed settings command 修改该值后，仍按配置 revision 原子提交并在重启时从当前环境恢复。

`updates.check_automatically` 默认 `false`；新配置不会在启动时主动检查更新。
`updates.check_interval_hours` 以整小时存储，默认 `24`，接受 `1..=8760`。
关闭 `updates.check_automatically` 只会停止调度，不清空已保存的间隔；重新开启后继续使用该值。
该字段只控制自动检查，不改变手动检查入口。

Overlay 可见性是 runtime 会话状态，不写入 `config.json`。每次启动都以可见状态创建 overlay；设置页使用
`settings.overlay.hide_model_window.label` 将状态投影为“隐藏模型窗口”开关，开关选中表示已隐藏且默认未选中。
设置窗口或 `toggle_overlay` 快捷键只改变当前进程的 runtime snapshot，进程退出后不恢复隐藏状态。

`overlay.hide_on_pointer_hover` 默认 `false`，`overlay.hide_on_pointer_hover_delay_seconds` 默认
`0`（立即隐藏）。两者只在窗口呈现层生效：开启后指针进入 overlay 窗口矩形并停留满延迟时间，
窗口渲染 alpha 在 300ms 内降到 `0`，同时指针事件立即穿透；指针离开后 alpha 在 300ms 内恢复，
穿透状态回到 `overlay.click_through`。窗口本身不隐藏、不销毁，也不改变
runtime 的 overlay visibility。延迟值在首版收窄为 `0..=60` 秒，理由见
`bongocat-config` 中 `OverlayConfig::hide_on_pointer_hover_delay_seconds` 的文档注释。该字段以
整秒存储，与设置页显示和输入的单位一致；overlay frame loop 仍以毫秒计时，只在
`OverlaySessionOptions` 边界换算一次。

`overlay.hold_modifier_to_interact` 默认 `null`（没有键）。设置后，按住该**物理**修饰键期间，
overlay 同时暂停「指针穿透」和「指针悬停隐藏」：窗口不再把指针事件传下去，悬停隐藏状态机按
「关闭」复位并把 alpha 淡回 `opacity_percent`，因此一只配置成透明的猫仍然能被抓住拖动。松开键后
两者立即回到配置值；该字段不修改 `overlay.click_through`、`overlay.hide_on_pointer_hover` 或
它们的延迟，落盘值不变。它不作用于 `overlay.hide_on_idle`。取值是八个 HID 修饰键之一
（`0xE0..=0xE7`）的 `snake_case` 名称，左右两侧是两个不同的值而不是一个家族；名称之外的字符串由
严格 v1 解析拒绝，不做「最接近的修饰键」猜测。字段带 `#[serde(default)]`，旧配置文件缺失时按
`null` 读取。判定依据是 runtime snapshot 的 `input.pressed_modifiers`，即 runtime 自己持有的
pressed set 在修饰键词汇表上的投影；因此按住状态由 release、reconcile 或 reset 结束，不依赖
UI 是否在运行。overlay 在每次 frame tick 内重新读取该投影（与悬停隐藏同一时机），读取该字段
不触发原生窗口重建。

`overlay.hide_on_idle` 默认 `false`，`overlay.hide_on_idle_delay_seconds` 默认 `10` 秒。开启后，
键盘、鼠标与手柄在延迟时间内都没有新输入事件时，窗口渲染 alpha 在 300ms 内降到 `0`，指针事件
立即穿透；任何新输入（新的输入事件序号、新的光标采样时间戳或新的手柄轴采样）重新开始计时，alpha
在 300ms 内恢复。它与悬停隐藏共用同一个呈现通道，两者的 alpha 相乘，指针穿透取两者的或；两者都只
改变呈现层，窗口、frame loop 与 runtime overlay visibility 不受影响。判定依据是 runtime snapshot
中的输入计数器，因此输入服务不在 `Running` 状态时该功能关闭，最坏情况是窗口保持可见。两个字段都带
`#[serde(default)]`，旧配置文件缺失时按默认关闭、延迟 10 秒读取，而不是解析失败。

`input.mouse.force_move` 默认 `false`。开启后，指针位置不再取操作系统的绝对光标位置，而是由设备
报告的相对位移逐次累加得到：以绝对光标位置为种子，累加每个采样之间的 `dx`/`dy`，并夹在当前显示器
viewport 内。这解决的是「前台应用捕获指针、把光标钉在一处」的场景——多数全屏游戏会这样做，此时绝对
位置不再变化，但设备仍在报告每一次移动，因此按绝对位置跟随的猫会停住，而按相对位移累加的猫能继续
跟随。累加器在第一个采样和 viewport 变化时重新用绝对位置对齐，所以跨显示器不会把位移带进错误的
坐标系；开启与关闭、以及输入 Reset 都会清空累加值，旧位置不会被再次推进。代价是开启期间由设备以外
的方式移动的指针（程序化 warp、绝对定位设备）不会被跟随，所以默认关闭。该字段带 `#[serde(default)]`，
缺失 `input.mouse` 命名空间的旧配置按关闭读取，不进入恢复流程。

`system.show_status_icon` 控制 Windows 托盘或 macOS 菜单栏状态图标，不销毁系统菜单的
唯一事件 owner。托盘菜单与 overlay 右键菜单是同一 owner 下的两个 popup 根，共享强类型 action
映射和事件队列，但展示不同的菜单项集合。修改时先通过有界主线程 bridge 应用平台显隐，成功后才按
expected revision 原子提交配置；平台失败不提交，配置失败则恢复旧的平台可见性。启动直接应用当前 v1
值，隐藏后仍可通过设置窗口、Windows 单实例唤醒或 macOS application reopen 恢复入口。

`system.show_taskbar_icon` 只控制 Windows 模型窗口的任务栏按钮，默认 `false`，也不隐藏或
销毁窗口，更不影响设置窗口；设置窗口始终保留它自己的任务栏按钮和原生标题栏。默认关闭是
刻意的：模型窗口本身是一个无标题栏的 `WS_POPUP`，它在任务栏里的按钮没有对应的窗口可供
用户操作，设置窗口才是可用的任务栏入口，因此默认不额外占用一个任务栏位置，需要的用户自行
打开。macOS 不把该字段解释为 Dock 图标。修改时先在主线程把模型窗口的
`WS_EX_APPWINDOW`/`WS_EX_TOOLWINDOW` 切换并回读，成功后才按 expected revision 原子提交
配置；平台失败不提交，配置失败恢复旧值。启动把当前 v1 值写进 overlay 会话选项，模型切换
或圆角等需要重建 HWND 的变化沿用会话已应用的值。

`system.show_dock_icon` 是 macOS 程序坞图标的唯一来源，默认 `false`。默认关闭是刻意的：产品
启动时以 `NSApplicationActivationPolicyAccessory` 运行，本来就没有程序坞图标，菜单栏状态图标
才是入口，字段加入前后行为一致。它是进程级激活策略而不是窗口样式，所以与
`show_taskbar_icon` 分列两个字段、互不解释：开关打开切到 `Regular`，关闭切回 `Accessory`。
overlay 启动时才设置该策略，因此启动恢复必须在 overlay 会话建立之后应用，否则会被覆盖。
该值与设置窗口是否存在无关：没有窗口时也要生效。修改时先在主线程改策略并回读 `activationPolicy`，
成功后才按 expected revision 原子提交配置；平台失败不提交，配置失败把策略恢复为旧值。

登录启动不属于配置字段。它是可被系统设置或其它进程改变的平台能力，settings service 只读取
typed platform snapshot，并仅在显式用户 command 时调用平台 adapter；不得持久化第二份布尔值。

`logging.level` 默认 `info`，使用 `error`、`warn`、`info`、`debug`、`trace` 五个闭合值；该值
是应用与 Cubism Core 共用的写入阈值，数值越小只保留越严重的记录。`logging.retention_days`
默认 `7`、范围 `1..=30`，降低后立即按当前环境重新收敛旧文件。日志始终先按 UTC 日切换，再按
`1 MiB` 单文件上限切分；轮转方式、单文件上限、目录总字节和文件数量都是防止异常增长的安全策略，
没有对应的用户配置项。

`model.play_motion_audio` 默认 `false`。设置页把它呈现为"动作音效"开关，也就是正向字段的直出：
打开后，带音效资源的 motion 在播放时同时播放该音效；关闭时 runtime 既不预解码也不发布 `Play`。
默认关闭是对旧版行为的刻意收窄：`docs/migration/legacy-behavior-inventory.md` 记录的旧版观察是"默认音效开"，
因此旧版第一次启动就会出声，用户还没打开过任何设置页面。当前版本把是否出声交给用户，新装或新建的
配置一律静音，只有显式打开开关之后才会有声音。

`shortcuts.model_behaviors_enabled` 默认 `false`，只决定配置中的
`shortcuts.model_behavior_bindings` 是否进入活动的 `CompiledShortcuts`：关闭时不改写、不删除这些绑定，
只把它们排除在平台匹配表之外，`shortcuts.command_bindings` 里的应用级快捷键不受影响；重新打开时无需
重录即可恢复全部已校验绑定。

`model.random_behavior.mode` 决定模型在无人操作时自己播放什么，取值 `off`（默认）、`expressions`、
`motions` 或 `motions_and_expressions`。`off` 之外的三种模式下，runtime 以可注入的单调时钟按
`model.random_behavior.interval_seconds` 周期性从当前模型声明的对应类别列表中均匀选择一个
（每个声明项等权；`motions_and_expressions` 不是 motion 与 expression 各占 50%，而是两类声明项
在同一个池子里等权）。mode 先收窄候选集合再抽取，所以选中项一定属于用户允许的类别。模型没有声明
所选类别的行为时保持无操作，不退回另一类，也不把空选择当成错误。改选 `off` 或重新打开会清除待触发
的截止时间。第一次选择在一个完整间隔后发生，模型成功切换、修改 mode 或修改间隔都会重新开始计时。间隔
表示相邻选择事件之间的最短周期，不等待前一个动作自然结束；因此较长动作可能在下一个周期被新的随机选择
替换。自动 motion 使用 `Idle` 优先级，不会替换正在进行的手动 `Normal`/`Force` 动作。
`model.random_behavior.interval_seconds` 接受 `1..=3600`，默认 `30`，即使 mode 为 `off` 也必须是
合法值。该功能与 `shortcuts.model_behaviors_enabled` 独立，后者只控制全局快捷键门禁。

`model.gamepad_auto_switch.enabled` 默认 `false`。打开后，连接手柄时切换到
`connected_model`，断开最后一个手柄时切换到 `disconnected_model`；两个目标都是完整
`{ id, source }` 或 `null`，`null` 是默认值，含义是「上次在该输入族上使用过的模型」。
「上次使用」是会话内的事实而不是配置字段：每次模型成功激活后按其 `input_mode` 记入
对应族，手工选择与自动切换一视同仁；某一族还没有使用记录时该方向无目标，切换不发生。
自动切换与手工选择写同一处 `model.selected_model`，因此重启后恢复用户最后看到的模型，
不存在第二份「当前模型」事实。目标 id 与 `model.selected_model.id` 使用同一套可移植
model id 规则；删除导入模型时两个目标会在同一次提交中一起清除。完整通路见 ADR-0071。

`model.remember_last_expression` 默认 `false`，`model.last_expressions` 默认 `[]`。表情是每个模型
自己的资源，同一个名字在不同模型里指向不同文件，因此「上次使用的表情」永远是关于某一个模型的
问题，记录也按模型身份分别保存：列表中每个元素是 `{ model: { id, source }, expression }`，同一个
模型最多一条。打开开关后，模型在启动或被切换为当前模型时播放自己那条记录里的表情，因此切回一个
模型会回到它上次离开时的样子。没有记录、或记录里的表情已不在模型包中时，模型保持自己的默认表情，
不报错也不影响当前模型。

记录与开关是分开的：记录只由用户主动触发的表情产生——快捷键页面「播放」按钮，以及绑定到某个
`expression:<name>` 的全局快捷键。`model.random_behavior` 自动播放的表情不写入记录，否则下一次
启动恢复的会是一个随机表情而不是用户选过的那个。开关只决定是否播放，不决定是否记录：关掉开关会
停止恢复但保留已记住的内容，重新打开时恢复用户原本选过的表情，而不是从空白开始。删除导入模型时
该模型自己的记录会在同一次提交中一起清除；同 id 的内置记录指向另一个模型，因此保留。
`model` 语义见 `docs/technical-design.md` 的模型行为小节。

`overlay.maximum_fps` 是 `15..=240` 的 overlay 目标帧率。它决定 runtime 周期求值、GPUI 产品 frame
source 与独立 overlay run loop 的下一帧间隔，间隔按**帧截止时间**计算（单帧工作耗时由等待吸收），
因此只要单帧工作能在间隔内完成，实际帧率就等于设置值；overlay 隐藏时三者统一降到 `100 ms`。
它不是硬上限：输入边沿可以提前触发一次求值以压低输入延迟，这类帧不消耗周期槽位，被呈现的帧率仍由
frame source 的节拍决定，与用户设置的差集只体现为多余的、会被 overlay 合并掉的渲染帧。越界值在
typed command 与配置校验两处都被拒绝并保留旧值。语义来源与参考实现的对照见
`docs/migration/bongo-cat-mver-frame-rate-semantics.md`。

`shortcuts.commands_enabled` 默认 `true`，是应用级快捷键的同类门禁：关闭时
`shortcuts.command_bindings` 不进入活动的 `CompiledShortcuts`，绑定同样不被改写或删除，
`shortcuts.model_behavior_bindings` 也不受影响；重新打开时无需重录。两个门禁彼此独立，
各自由快捷键页面自己分组内第一行的开关控制。

门禁的唯一实现点是 `ShortcutConfig::active_bindings`（"此刻生效的绑定"的唯一投影，模型侧的活动
模型过滤也在同一处），应用层与平台层不再判第二次。设置页面的两个开关是"启用"方向，也就是正向字段
的直出：可见开关、辅助功能节点、settings command 读同一个布尔值，全链路没有取反；两行都只带标题、
不带描述（标题已经表达了它的作用）。

默认关闭是对旧版行为的刻意收窄。旧版在模型加载完成后无条件为每个 motion 和 expression 自动分配
一整层 `primary + [Shift/Alt] + 数字/字母` 组合键（`pre-refactor:src/composables/useModel.ts` 的
`getBehaviorShortcut`），用户即使从未打开行为列表也已经背上一批全局快捷键。Native 版本按维护者
决定移植这套自动分配（`docs/migration/legacy-behavior-inventory.md` 中该项已上调为 `P0 首发`），但把"是否
让这些组合键真正生效"交给用户：分配照常写入 v1 配置、在快捷键页面可见且可逐项修改，只有开关打开
后才进入平台匹配表。这与旧版不同——旧版没有这个开关。

自动分配的契约与旧版一致：`primary` 在 macOS 是 `Command`、其它平台是 `Control`；分层顺序为
`[primary]`、`[primary, Shift]`、`[primary, Alt]`、`[primary, Shift, Alt]`；每层先走数字
`1234567890` 再走字母 `QWERTYUIOPASDFGHJKLZXCVBNM`，共 `4 × (10 + 26) = 144` 个名额
（`bongocat_config::BEHAVIOR_SHORTCUT_CAPACITY`）。模型的行为顺序是声明顺序：先按 motion group
的声明顺序遍历组内 motion，再遍历 expression；行为 id 沿用 `motion:{group}:{index}` 与
`expression:{name}`。超过 144 个的行为保持未绑定，与旧版返回空字符串一致。

三处有意的行为差异，都是为了让分配结果一定是合法配置：

- **同一作用域内已被占用的组合键跳过，不复用。** 旧版按位置索引取组合键，用户改动过某一项之后，
  后续行为可能被分到一个已被占用的组合键；Native 的 `shortcuts.conflict` 校验会因此判定整份配置
  无效，而不是仅仅产生歧义。作用域是"应用级 command 绑定 + 该模型自身的绑定"。
- **应用级 command 绑定同样计入占用。** 旧版把窗口快捷键与行为快捷键放在两个 store 里，尽管两者
  都是全局注册，因此可以互相撞车。
- **编号对每个模型独立从第一个名额开始。** 其它模型已占用的组合键不计入占用，因为同一时刻只有当前
  模型的绑定生效：配置按模型保存绑定，只有当前模型的绑定进入平台编译表。因此第二个激活的模型拿到
  的仍是 `primary + 1` 起的一段，而不是接着上一个模型往后排。

分配是幂等的：已有绑定的行为永不重写，所以模型每次激活都可以安全地重复执行，只会补上用户尚未
录制的那部分。因此快捷键页面的每一项都同时具备"有默认值"和"可单独修改"两种性质——修改过的项在
后续激活与"恢复默认"之间保持用户的值，未被修改的项则回到默认分层。

⚠️ 由此产生一个用户可见的不对称，需要明确记录：快捷键页面清除快捷键绑定（逐项"清除"或
提交空集合）对 `shortcuts.command_bindings` 是**持久**的，对
`shortcuts.model_behavior_bindings` **不是**——下一次模型激活（重启、切换模型，或再次激活同一个模型）会把
该模型未绑定的行为重新补上默认组合键。这是旧版行为的直接结果（旧版每次模型加载都无条件重分配、
没有开关），所以"让这些组合键不生效"的正确手段是 `shortcuts.model_behaviors_enabled` 开关，而不是
靠清空。`bongocat-app` 的
`clearing_all_shortcuts_does_not_survive_the_next_activation` 把这个不对称钉住：改动任一侧都必须
是显式决定，而不是顺手改掉。

窗口圆角（`overlay.corner_radius_percent`）与指针悬停隐藏（`overlay.hide_on_pointer_hover`、
`overlay.hide_on_pointer_hover_delay_seconds`）原本属于 `P1 首发后` 范围，现按维护者决定上调为
`P0 首发`，作为当前 v1 字段进入初始版本。这不引入迁移或兼容逻辑：初始版本仍是全新首版，
三个字段直接写在当前 v1 schema、默认值、fixture 与实现中。

`appearance.language` 是严格的十值枚举：`system`、`zh-CN`、`zh-TW`、`en-US`、`ar-SA`、`vi-VN`、
`pt-BR`、`ko-KR`、`fr-FR` 和 `ru-RU`，默认 `system`；未知值由当前 v1 解析入口直接拒绝，不提供 alias、迁移或 fallback。
`system` 在每次启动时读取平台首选 locale，按 primary subtag 归类（RFC 4647 language-subtag
fallback）：`ar`、`ar-EG`、`ar-SA` 等阿拉伯语 locale 映射为 `ar-SA`，`vi` 与 `vi-VN` 等越南语
locale 映射为 `vi-VN`，`pt` 与 `pt-PT` 等葡萄牙语 locale 映射为 `pt-BR`，`ko` 等韩语 locale 映射为
`ko-KR`，`fr`、`fr-CA` 等法语 locale 映射为 `fr-FR`，`ru`、`ru-KZ` 等俄语 locale 映射为 `ru-RU`，
英语和所有其它 locale 都映射为 `en-US`。`zh` 是 primary subtag 唯一无法判定的情形：简繁是
不同书写体系而非地区变体，因此 `zh-Hant` 与 `TW`/`HK`/`MO` 映射为 `zh-TW`，其余 `zh` 标签映射为
`zh-CN`。系统解析结果只决定实际显示语言，不覆写持久化偏好；显式选择 `zh-CN`、`zh-TW`、`en-US`、
`ar-SA`、`vi-VN`、`pt-BR`、`ko-KR`、`fr-FR` 或 `ru-RU` 时不受系统 locale 影响。

捕获的键盘按键没有超时配置，`input` 因此只有 `gamepad` 一个命名空间。清除一个已按下
control 的路径是且只有三条：可靠的 KeyUp、平台 pressed-set 校正触发的 reconciliation，
以及生命周期 Reset。经过的时间不构成释放：一个用户仍按住的按键和一个丢失的松开事件
在时长上无法区分，用时长区分就是把一帧变慢变成一只猫不再相信的按键。

## Shortcut Chords

快捷键配置仍以字符串持久化，但在写入前必须通过平台无关的 chord 校验。每个 chord
包含零个或多个修饰键和恰好一个 key，使用 `+` 分隔；修饰键接受
`Control`/`Ctrl`、`Alt`/`Option`、`Shift` 和 `Meta`/`Command`/`Cmd`/`Win` 别名。
key 必须属于稳定的物理键闭合集合：`A`-`Z`、`0`-`9`、`F1`-`F12`、legacy 设置页
支持的标点、编辑键和导航键；`KeyA`/`Digit1` DOM code 作为输入 alias 接受，持久化仍分别
规范化为 `A`/`1`。每个 key 在编译后携带平台无关的 USB HID usage，未知 token 在配置
提交前拒绝。校验器以固定顺序
`Control+Alt+Shift+Meta+Key` 规范化别名和输入顺序，并拒绝重复修饰键、多 key、空
片段及非法 key。

规范化后的 chord 在 `shortcuts.command_bindings` 与 `shortcuts.model_behavior_bindings` 之间共享唯一
命名空间；同一 chord 不能绑定多个 command。模型行为之间则按作用域判定：同一完整模型身份
`{ id, source }` 内不能
重复，且不得与任何 command 冲突，但**不同模型之间允许复用同一 chord**——只有当前模型的绑定会进入
平台编译表（`ShortcutConfig::active_bindings` 先按模型投影再 `compile()`），这是每个模型都能从
`primary + 1` 独立编号的前提。该规则只冻结持久化和冲突检测语义，物理 key 映射、系统注册和捕获
仍由后续平台 adapter 负责。

应用 command 使用闭合集合：`toggle_overlay`、`open_settings`、
`toggle_ignore_mouse_input`、`toggle_ignore_keyboard_input` 和 `toggle_ignore_gamepad_input`。三个
`toggle_ignore_*_input` command
分别通过 settings service 切换对应的模型输入门禁；它们不停止平台采集，也不绕过现有的
配置 revision、快捷键门禁和冲突校验。模型水平翻转、鼠标穿透和始终置顶只保留在设置与右键菜单
中，不再是可绑定的 application command。未知 command 在配置提交前拒绝。
模型行为使用 `motion:<group>:<index>` 或 `expression:<name>` 形式；绑定携带完整模型身份
`{ id, source }`，runtime 在动作进入队列前接收解析后的强类型 motion/expression identity。
行为 ID 不接受旧版的复合模型路径或任意未定义 kind。

Settings service 提供 `SetShortcuts` typed command。它携带 `expected_config_revision`，在当前
环境 writer lock 内执行原子提交；revision
过期或绑定校验失败时保留当前 config、runtime 和 snapshot；清除绑定可通过提交空的
`commands`/`model_behaviors` 集合完成。
提交前会把已接受的 application command、model behavior 和 chord 写成 canonical spelling，
因此别名、输入顺序和多余空白不会在重启后改变 snapshot 表示。

平台层在启动或快捷键配置成功提交后，可调用 `ShortcutConfig::compile()` 将这些持久化绑定
编译为 `CompiledShortcuts`。编译结果只包含闭合的 application command 或带 model id 的
typed model action，并拒绝非法 action、非法 chord 和跨域重复 chord。平台 adapter 负责把
原始事件映射为 USB HID usage 与四位 modifier mask，再通过
`CompiledShortcuts::resolve_hid_usage()` 匹配；原始平台 keycode、窗口句柄和 callback 数据
不会进入配置或编译结果。正式平台 crate 的 `ShortcutMatcher` 复用该解析结果，聚合左右
modifier、抑制重复 key down；binding replace 保留 pressed set 以避免 held-key repeat 误触发，
明确 reset 清空、reconcile 以平台状态覆盖 transient pressed state。系统级注册、
事件捕获、清除/恢复默认 UI 和匹配后的 command 执行仍属于后续平台/UI/runtime 接线工作。

窗口坐标、pressed state、权限结果、模型解析缓存和 renderer 状态不属于 `config.json`。可恢复窗口布局写入 `window-state.json`；其余瞬时/派生状态不持久化。

## Window State v1

- `window-state.json` 使用独立的 `schema_version: 1`，只保存可恢复的 settings 与 overlay 窗口布局。
  它不是用户配置，不参与 `config.json` 的 revision、backup 或 recovery-only 状态机。
- `settings_window` 为空时，窗口在鼠标当前所在显示器居中以 `800x600` 打开。非空值保存 GPUI
  逻辑坐标 `x`/`y`、逻辑尺寸 `width`/`height` 和 `maximized`；坐标允许负值，限制在
  `-1000000..=1000000`，尺寸限制为宽 `640..=16384`、高 `480..=16384`。
- `overlay_window` 为空时，以 `350px` 作为 `100%` 的默认逻辑宽度，高度按当前模型
  Canvas 宽高比自适应，两者应用当前缩放后在鼠标所在显示器居中；非空值优先
  保存并恢复完整坐标和尺寸，不重新应用默认宽度，尺寸限制为
  `64x64..16384x16384`。模型切换和非尺寸配置更新沿用完整 bounds；显式修改缩放时按比例更新
  尺寸并保存新结果。
- 恢复前再次检查窗口与当前显示器是否相交；显示器移除或完全离屏时回到居中默认布局，
  并以实际可见 bounds 更新内存 window state。fullscreen 不作为可恢复设置窗口状态。
- 缺失、损坏、未知字段、越界值或读取失败只忽略 window state 并使用默认布局，不阻塞
  `config.json`、runtime 或 recovery-only 窗口。非 v1 window state 同样回退默认布局，且当前版本
  拒绝覆盖该文件。
- window state 使用环境内独立的 `locks/window-state.writer.lock` 和原子替换；提交后重新读取并比较 typed
  window state，验证失败恢复替换前 bytes。它不创建 config backup/quarantine，也不读取另一环境。
- GPUI bounds observer 只更新共享 typed 内存 tracker，不执行文件 I/O，并在连续变化停止 150 ms
  后通知 settings service worker。overlay frame source 只在完整 bounds 变化时通知同一 worker；
  worker 及时原子提交，正常 shutdown 前仍强制 flush。双平台设置窗口隐藏/重显、
  配置更新和模型切换都读取最新状态；失败形成稳定匿名错误但仍继续停止 runtime/audio 等 owner。

## Initial Version Boundary

- 初始版本是全新的。当前完整配置直接定义为 `schema_version: 1`，包括
  `appearance`、`overlay`、`input`、`logging`、`model`、`shortcuts`、`system`、`updates`
  和本文件列出的全部现有字段。overlay 可见性是 runtime 会话状态，不属于配置。
- 开发期间新增字段直接修改 v1 的 Rust 类型、JSON Schema、默认值和 fixture；不保留开发
  中间结构，不实现 migration、字段 alias、旧数据转换或历史版本判断。
- 解析入口只接受完整 v1，并明确拒绝其他版本且不改写原文件。该入口为首次正式发布后的迁移机制
  保留边界；发布前不包含任何迁移实现，发布后再以实际发布的 v1 为唯一迁移基线。
- `model.selected_model` 要么为 `null`，要么是完整的 `{ "id", "source" }` 对象；`source` 只能是
  `imported` 或 `built_in`。模型行为快捷键的 `model` 绑定也使用同一完整身份，不能只保存 id。
- `model.imported_models` 只记录用户导入模型的元数据：`id` 是稳定唯一、跨平台可移植的
  存储 key（与导入目录名一致，标题修改不影响它），`title` 是可编辑的显示名称，首次导入
  默认取来源文件夹名；`input_mode` 是导入时确定的必填模式，闭合集合为 `standard`、`keyboard`、
  `gamepad`。Mver 导入写入实际选中的 source section；普通包在 staging 提交前按 `left-keys`/
  `right-keys` 资源判定，判定失败直接拒绝导入，不写入 store 或配置。列表内 `id` 不得重复；
  `title` 去除首尾空白后不得为空且不超过 128 个字符。**列表顺序是导入顺序，也是模型页上这些
  卡片的显示顺序**：导入把新记录追加到末尾，删除只移除对应记录、不重排其余记录，因此新导入的
  模型出现在模型页末尾并保持原位。改名就地修改已有记录的 `title`，保留 `input_mode`，不改动
  列表顺序；该列表不得整体排序后写回。
- `model.built_in_models` 记录内置模型（随构建分发的 `resources/models/<id>`）被改名后的元数据，
  只保存 `id` 与 `title`，其模式由构建拥有的稳定 id 派生，不在用户配置中重复保存；校验规则与
  imported 的身份/标题规则相同，且**两个列表各自独立判重**：同一个 id 可以同时出现在两边
  （内置 `standard` 与用户导入的 `standard` 是两张卡片）。列表为空表示所有内置模型都还用构建
  给的名字。该列表的写入只来自改名，没有任何导入、删除或裁剪路径。
- 内置模型的封面替换不走配置：内置包位于 app 包内（macOS `Contents/Resources/models`、Windows
  安装目录），产品不得写入，替换封面存放在用户数据根的 `model-overrides/<id>/resources/cover.png`
  （与模型包内封面同名同层级），由设置页按来源读取。

## Backup Retention

- 每份备份是内部 JSON envelope，包含 `backup_format_version`、`created_at_unix_ms`、
  `source_schema_version`、16 位小写十六进制 `source_revision` 和原始 `config` 值。
- 文件名使用 `config-<20-digit-order>-<5-digit-sequence>.json` 自有命名空间。排序键不会因
  系统时钟回退而倒退；envelope 时间仍记录真实持久化墙上时间。
- 每个环境最多保留最新 8 份、总计最多 8 MiB，最旧优先清理。其他文件不参与计数或删除。
- 备份创建或 retention 收敛失败会中止配置替换，继续保留当前 `config.json`。

## Write Failure Contract

- 项目稳定区分 `PermissionDenied`、`StorageFull` 和 `TargetOccupied`。前两类分别覆盖操作系统的
  权限/只读文件系统与空间/配额不足结果；固定 `config.json.tmp` 已存在，或原子写入返回等价
  的文件/目录占用结果时归为 `TargetOccupied`。其他 I/O 失败保持通用错误。
- settings service 将三类原因映射为匿名且可操作的 typed error code，不公开配置路径、临时路径或
  操作系统原始错误文本；失败 command 不推进 settings revision，也不修改 runtime snapshot。
- atomic writer 只删除本次调用已成功创建的 temp。创建前已存在的文件、目录或符号链接，以及在
  检查与 `create_new` 之间并发出现的条目都不得删除；写入失败继续逐字节保留 current。
- 测试在 temp 创建前注入权限失败、创建后注入空间不足，并使用真实文件/目录占用 temp target；每种情况
  都验证 current 保留、partial temp 清理边界和稳定 settings error。

## Corruption Recovery

- 当前 `config.json` 无法 parse 或 validate 时，在当前环境 writer lock 内按文件名从新到旧
  检查自有备份；未知文件、目录和符号链接不作为候选，也不得读取另一环境。非 v1 schema
  直接报告不支持并逐字节保留，不尝试转换或恢复为其他结构。
- 候选必须同时通过 envelope 格式版本、非零创建时间、源 schema 与内嵌 config 一致性、
  16 位规范化 source revision 以及完整 Native typed validation。未知格式、非 v1 schema、revision
  不匹配和损坏候选会被跳过；只恢复第一个完全有效的 v1 候选，并原子写回规范化 JSON。
- 替换前把损坏的当前文件逐字节保存为
  `config-corrupt-<20-digit-order>-<5-digit-sequence>.bin`。该自有 quarantine 每环境最多保留
  最新 4 份、总计最多 8 MiB；其他文件不参与计数或删除。
- 写回后必须重新读取并验证 config 与 revision。应用只保留恢复源 schema 和跳过的较新候选数，
  不把路径、原始配置或底层 I/O 文本放入 snapshot。
- 没有有效候选、损坏原文超过 quarantine 上限、归档/收敛失败或写回验证失败时明确报错；不得
  静默创建默认配置。写回验证失败会尝试把原始损坏字节恢复到 `config.json`，quarantine 仍保留。

## Safe Recovery Mode

- 当 current 损坏且所有自有 backup 候选均无效时，`ConfigStore::load_or_default` 返回
  `NoValidRecoveryBackup`，不得创建默认配置或覆盖原文件。Application 将该结果转换为匿名的
  `RecoveryRequired { checked_backups }`，启动 recovery-only settings 窗口，不创建 overlay/GPU、
  不激活模型；所有业务写入、模型、启动项和 overlay command 在此状态被拒绝。
- 用户必须显式发送 typed `RestoreDefaultConfiguration`。store 在同一 writer lock 内重新检查
  current，拒绝非 v1 schema、有效 current 或已恢复状态；确认仍损坏后把原字节写入现有有界
  `config-corrupt-*` quarantine，再原子写入、flush、读取并验证 v1 默认配置。成功后返回
  `DefaultsRestoredRestartRequired`，保留 recovery-only runtime，必须重启才恢复正常业务状态。
- 恢复 command 失败不得覆盖 current；quarantine、默认写入或验证失败均返回稳定错误。Diagnostics
  只显示状态和候选计数，不显示路径、原始 bytes、时间戳或底层 I/O 文本。
- Diagnostics 始终提供 typed `OpenConfigBackupLocation` command，包括 `RecoveryRequired` 状态。
  settings 协议不携带目录参数：Application 从当前环境 `StorageLayout.backups` 派生路径并交给 platform
  adapter；UI/snapshot/error 不得接收绝对路径或原始 OS 错误。成功打开目录不改变业务状态或 settings
  revision，失败映射为稳定的 `BackupLocationOpenFailed`。

## Interrupted Commit Recovery

- 正式提交先以 `create_new` 在 `config.json` 同目录写入固定的 `config.json.tmp`，完整写入并
  `sync_all` 后才执行跨平台原子替换。替换后重新读取并验证 typed config/revision，再删除 temp；
  可处理的写入、替换、清理或验证失败会尝试恢复旧 current 并清理 partial temp。进程被强制终止
  时，已经 flush 的 temp 可保留到下一次启动。
- 启动恢复与后续 load/default creation 共用一个 writer lock guard。只有该路径以 10 ms 间隔、
  最多 1 秒等待异常退出后的 OS lock 释放；普通 commit 冲突立即返回 `LockUnavailable`。
- temp 有效且 current 有效或使用非 v1 schema 时，current 优先，temp 归档为 stale；current 缺失时
  提升 temp；current 损坏时先逐字节 quarantine current，再提升 temp。temp 无法 parse 或 validate
  时归档为 invalid，不覆盖 current；若 current 也缺失，归档后按正常首次启动创建默认值。
  temp 使用非 v1 schema 时逐字节原样保留并返回 `UnsupportedSchema`，不得归档或转换。
- interrupted archive 使用
  `config-interrupted-{stale|invalid}-<20-digit-order>-<5-digit-sequence>.bin` 自有命名空间；两类
  合计每环境最多保留最新 4 份、总计最多 8 MiB，未知文件不计数、不读取且不删除。恢复重启必须
  幂等，Development/Production 不得共享 candidate、archive 或 lock。
- app 只保留 `ArchivedStaleTemp`、`ArchivedInvalidTemp` 或是否替换损坏 current 的
  `PromotedTemp` 匿名动作；不得向 runtime/settings 暴露路径、配置内容、时间戳或底层 I/O 文本。

## Environment Isolation

`Development` 与 `Production` 使用同一 schema、默认值和相对目录结构，只由数据根目录区分。配置内容不保存环境字段，也不能引用另一环境的绝对路径。

路径与构建约束见 ADR-0008。
