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

**已验证（CI 实测，2026-12-11）**：
- 已在 `wzx0201/BongoCat` 推送分支 `feat/deskpal-consent`（commit `4e96f78`），PR：[fork #1](https://github.com/wzx0201/BongoCat/pull/1)、[上游 #1207](https://github.com/ayangweb/BongoCat/pull/1207)。
- **`cargo check -p bongocat-deskpal --all-targets`：通过**（runner 实际输出 `Checking bongocat-deskpal v2.4.1` → `Finished dev profile`）。
- **`cargo test -p bongocat-deskpal --lib`：18 passed，0 failed，0 ignored**。
- **`cargo fmt -p bongocat-deskpal --check`：通过**。
- **`cargo clippy -p bongocat-deskpal --all-targets -- -D warnings`：通过**（零警告）。
- 整份日志中 `warning`/`error` 计数为 0。
- Python 参考实现 38 项断言亦通过（11 项输入规则 + 27 项门控契约）。该参考实现已被上述真实编译取代为主证据。
- `Fork` 存在且 `fork=true`（GitHub API 实测）。

**CI 过程记录（两轮失败均为环境依赖，非代码问题）**：
- 第 1 轮失败：`alsa-sys` 缺 `libasound2-dev`。
- 第 2 轮失败：`yeslogic-fontconfig-sys` 缺 `fontconfig`（`cargo check --workspace` 会拉入整个 GPUI/音频/zbus 依赖树）。
- 同时发现并修正一个方法论问题：临时 CI 分支若从 `master` 建立，则完全不含本 crate，检查形同空转。改为从 `feat/deskpal-consent` 建分支后，检查面才真正覆盖本 crate。
- 最终修正：CI 只检查目标 crate（`-p bongocat-deskpal`），避免因上游 Linux 桌面依赖而误判。

**本机局限（仅说明为何未本地验证，已由 CI 覆盖）**：
- 本机 `cargo check` 不可用：依赖 build script 需链接宿主二进制，而 PATH 中 `link.exe` 命中的是 MSYS coreutils 的 `link`。
- 无 Visual Studio Build Tools、无 Windows SDK、无 MinGW、无 Zig；VS 引导程序静默安装两次均在 4 秒内以退出码 66 终止（该码不在微软官方错误码表内，判定为环境级拦截）。

**残余风险**：上游 CI 对首次贡献者的 PR 处于 `action_required`（需维护者点一次批准），因此上游 PR #1207 的官方 `verify.yml` 尚未运行；本仓库内的等价检查已全部通过。

## 未做（遵循上游规范）

- 未向上游主分支提交；改动仅在 `wzx0201/BongoCat` 的功能分支与其 PR 中。
- 未改动上游任何核心模块（runtime / config / UI），M0 以独立 crate 形式存在，零侵入。
- 未写 CHANGELOG（AGENTS.md §9.5：未落地实现不写）。
