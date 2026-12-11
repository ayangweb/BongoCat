# 《工位搭子》M0 — 输入→鱼干与隐私授权

状态：**代码已落地，完整 workspace 编译受本机环境限制未通过**（见"验证与局限"）。

## 已完成

- Fork：`ayangweb/BongoCat` → `https://github.com/wzx0201/BongoCat`（fork=true，master）。
  - `git clone` 因本机代理 502 失败，改用 GitHub API 下载 zipball 解压到本目录，源码内容与 fork 的 master 一致。
- 新增 crate `crates/bongocat-deskpal/`（`lib.rs` + `consent_page.rs`），并加入 workspace members。
- 保留 Apache-2.0：新 crate 继承 workspace 的 `license.workspace = true`；上游 LICENSE/NOTICE 未改动；未 commit/push（遵循上游 AGENTS.md §10）。

## 关键设计决策（对齐上游实现决策阶梯）

1. **不重新监听输入**：上游 `bongocat-input::InputDiagnostics` 已暴露 `keyboard_activity` / `mouse_activity` / 手柄边沿等**不含按键身份、文本、坐标、窗口标题**的聚合计数。M0 只消费这类计数，物理上无法泄露单次按键。
2. **纯函数核心**：`InputActivity::delta` / `fish` / `ConsentState` / `DeskPalSave::apply` 全部为纯函数 + 显式数值规则，配 8 个单元测试（重置拒绝、单调差分、权重与上限、授权门控、状态迁移、存档往返、清空资源、安心值封顶）。
3. **隐私授权状态机**：`NotAsked → Granted / Denied`，`Granted → Revoked`。未授权时 `apply()` 直接返回原账本，不累计任何资源；`clear_resources()` 清零资源但保留授权决定。
4. **严格存档契约**：`schema_version = 1`，未知版本明确拒绝，不静默迁移（对齐上游 §3 配置兼容规则）。
5. **授权页门控契约（`consent_page.rs`）**：把两个正交授权维度归一为单一结论。`SystemCapability`（系统输入监控能力，语义对齐 protocol 层 `SettingsInputCapability`：`name` + `available`）与 `ConsentState`（产品级授权）经 `evaluate_gate()` 得到 `AccrualGate`；仅 `Allowed` 可累计。`apply_gated()` 叠加在 `apply()` 之上，与产品级检查形成 AND——伪造的门控无法单独放账。
6. **页面视图模型（UI 无关）**：`ConsentPageModel` 只输出本地化 key（`title_key` / `body_key` / `status_key`）与稳定动作枚举 `ConsentAction { Accept, Decline, Revoke, OpenSystemSettings }`，动作列表按门控状态固定顺序。GPUI 层仅做「key → 文案、枚举 → gpui-kit 组件」的映射，不复制任何决策逻辑。

### 事实核查修正

- `gamepad_edges` 的**真实来源**是 protocol 层 `SettingsInputDiagnostics::platform_gamepad_button_edges`，不是 `InputDiagnostics`；后者只有 `keyboard_activity` / `mouse_activity`，没有手柄边沿字段。M1 接线须以 protocol 层为准。
- "复用现有 `SettingsInputCapability`"成立，但它位于 `bongocat-ui-protocol/src/settings/input_diagnostics.rs`，不在 UI crate；系统权限查询为 `bongocat-platform::input_monitoring_permission` / `request_input_monitoring_permission`。

## 数据流接入点（下一步 M1）

```
上游 InputDiagnostics（已有非身份化计数）
   └─ 每次 settings snapshot 采样 → InputActivity::delta(prev, cur)
        └─ DeskPalSave::apply(activity, active_seconds) → 鱼干/安心值
             └─ 写入本 crate 的本地存档（建议复用 bongocat-storage 的原子写）
```

- 隐私授权页建议挂在 `crates/bongocat-ui/src/window/navigation.rs` 的 `SettingsNavigationPage`，复用现有 `SettingsInputCapability`（macOS TCC / Windows 管理员权限）展示系统授权状态，叠加产品级 `ConsentState`。
- 上游已有输入权限查询（`bongocat-platform::input_monitoring_permission`）与 TCC 提示，M1 直接复用，不新造权限通道。

### M1 GPUI 接入清单（本阶段未实施，理由见"验证与局限"）

授权页内核已就绪，真正渲染到设置窗口仍需以下改动，须在具备 MSVC 链接器的工作站上逐步验证：

1. **协议层**：在 `bongocat-ui-protocol/src/settings/` 新增 deskpal 快照字段与 typed command（`SetDeskPalConsent { Accept | Decline | Revoke }`、`OpenInputSystemSettings`），遵循现有 `SettingsCommand` / `SettingsReply` 强类型模式，禁止 `set_value(path, any)`。
2. **运行层**：`bongocat-runtime` 提供 `SystemCapability { name, available }`（由 `input_monitoring_permission` 派生）与 deskpal 存档读写；存档写入复用 `bongocat-config` 的同目录临时文件 + 原子替换；资源累计走 `apply_gated`。
3. **UI 层**：`SettingsNavigationPage` 增加一个 `DeskPal` 页（注意同步 `index()` / `ALL` / `title_key()` / `icon()` / `legacy_aliases()` 及 `navigation.rs` 中依赖 `ALL` 长度的测试），在 `render.rs` 用 gpui-kit 组件渲染 `ConsentPageModel`，错误统一走 `Window::push_notification`，不建页面内错误条。
4. **本地化**：为 10 个 locale 增加 `deskpal.consent.*` key（`title` / `body.*` / `status.*` / `action.*`），运行 `tools/validate-locales.py`；省略号遵守单字符 `…` 约定。
5. **测试**：在具备工具链的机器上跑 `just check`（fmt + clippy `-D warnings` + workspace test + release check）与 `just dev-smoke`，补 `navigation.rs` 的页面顺序断言。

## 验证与局限

**已验证**：
- `Fork` 存在且 `fork=true`（GitHub API 实测）。
- `rustc/cargo +stable` 实测为 1.100.1；工具链存在但缺链接器。
- `rustfmt +stable --edition 2024 --check` 对 `lib.rs` 与 `consent_page.rs`：通过（格式化后无 diff）。rustfmt 能解析两个文件，说明语法层面无误；它不做类型检查。
- 核心算法经独立复核：单调差分用 `checked_sub` 拒绝重置、权重/上限/授权门控/状态迁移均符合设计。
- Python 参考实现共 38 项断言全部通过：11 项覆盖输入→鱼干规则，27 项覆盖新增授权页门控契约（系统优先、仅 `Allowed` 累计、伪造门控不可绕过、动作迁移、默认页安全、key 唯一）。这验证的是规则设计，不是 Rust 编译产物。

**未通过（环境阻塞，非代码问题）**：
- 本机实测 `cargo check -p bongocat-deskpal` 也失败：serde/serde_json 等依赖的 build script 需要链接宿主二进制，而 PATH 中 `link.exe` 命中的是 MSYS coreutils 的 `link`（报错 `link: extra operand`），非 MSVC 链接器。
- 排查确认：无 Visual Studio Build Tools、无 Windows SDK、无 MinGW gcc/ld、无 Zig，winget 安装因网络失败（0x80072efd）。
- 因此 18 个单元测试（原 8 + 新增 10）**均未实际执行**，类型检查也未完成。在已装 VS Build Tools C++ workload 的工作站上执行 `cargo test -p bongocat-deskpal --lib` 即可验证。

**残余风险**：`serde` derive 的 `rename_all` 与字段类型已按上游惯例书写，但未经编译器验证；首次在完整工具链构建时如出现编译错误，属预期内需修正项。

## 未做（遵循上游规范）

- 未 commit / push / 开 PR（AGENTS.md §10：未经明确要求不得提交）。
- 未改动上游任何核心模块（runtime / config / UI），M0 以独立 crate 形式存在，零侵入。
- 未写 CHANGELOG（AGENTS.md §9.5：未落地实现不写）。
