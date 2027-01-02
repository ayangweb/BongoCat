# ADR-0101: Window Tracking

Status: Accepted.
Date: 2026-12-30

## Context

Users asked to attach the BongoCat overlay to a specific desktop window so the
cat moves, resizes, hides, and stacks alongside that application like a window
widget instead of floating globally over unrelated apps.

Implementing window tracking touches configuration, runtime state, platform
enumeration, native overlay geometry/z-order, menus, and settings UI. It also
interacts directly with the existing `always_on_top` / topmost contracts on
Windows (ADR-0096) and macOS (`NSStatusWindowLevel`).

## Decision

### Configuration model and coordinate units

- Persist under `overlay.window_tracking` (all fields `#[serde(default)]` for
  forward compatibility with older configs):
  - `enabled` (default `false`)
  - `target_owner_name` (`Option<String>`, max 256 bytes)
  - `target_window_title` (`Option<String>`, max 512 bytes)
  - `anchor` (`top_left` | `top_center` | `top_right` | `bottom_left` |
    `bottom_center` | `bottom_right`, default `bottom_right`)
  - `offset_x`, `offset_y` (`i32`, `[-4000, 4000]`, default `0`)
  - `scale_with_window` (default `true`)
  - `hide_when_target_unavailable` (default `true`)
- OS window identifiers (`CGWindowID` on macOS, `HWND` on Windows) are runtime
  only and never persisted; restart/reopen reconnects via `target_owner_name`
  and optional `target_window_title`.
- `offset_x` / `offset_y` are persisted in **logical pixels** on both
  platforms (logical points on macOS; 96-DPI-normalized units on Windows).
  `TrackedWindowInfo` exposes the target window's effective DPI (`96` on macOS,
  `GetDpiForWindow` on Windows) so both offset projection and target-relative
  scaling normalize across mixed-DPI monitors and DPR changes without
  double-scaling or drifting.

### Matching, drag offsets, and scaling

- Direct lookup by bound window ID runs first each frame. When the target
  disappears, full OS window scans are throttled to `500ms`.
- Re-binding to a different window ID (including `None -> Some(new_id)` after
  an app closes and reopens) resets `reference_target_size` so the new window
  becomes the fresh 100% baseline.
- User drags update the logical offset relative to the anchor. Recent emitted
  total offsets are tracked so lagged configuration echoes rebase `drag_offset`
  without resetting drag state or bouncing back, while external offset updates
  (such as re-selecting the same window with offset `(0, 0)`) still apply.
  Drag persistence is debounced (`250ms` after the last movement, flushed on
  shutdown) rather than committing config every frame.
- Drag detection is suppressed whenever the overlay size changes, the screen
  layout changes, the target bounds change, or either the overlay or target
  monitor DPR changes.
- Fallback matching ignores tiny helper windows (`< 64` units) whenever a
  normal-sized window exists for that owner, and prefers the largest visible
  matching window so utility/popover windows cannot hijack tracking or skew
  `reference_target_size`.
- Manual scale changes (right-button resize drag or Settings slider) rebase
  `reference_target_size` to the current target window so the user's chosen
  size becomes the fresh 1:1 baseline with no stale multiplier (and the `25%`
  floor remains reachable even after moving across displays).
- Disabling tracking, losing/minimizing the target, or turning off
  `scale_with_window` restores the overlay to the configured `scale_percent`
  dimensions.
- Tracked bounds are clamped to connected displays when `keep_inside_screen`
  is enabled; when disabled, slight overhang is allowed, but a completely
  off-screen box is still pulled back onto a display.

### Z-order and relationship to ADR-0096 / `always_on_top`

- While actively locked onto a visible tracked window, window tracking owns
  the overlay's band and z-order:
  - **macOS**: matches the target window's `NSWindowLevel` and orders directly
    above the target via `orderWindow:relativeTo:` (`NSWindowOrderingMode::Above`).
  - **Windows**: matches the target window's topmost band (`WS_EX_TOPMOST`)
    and inserts directly above the target only when `GW_HWNDPREV` is a sibling
    in the same band. When the target is the topmost window in the normal band
    (so `GW_HWNDPREV` is a topmost window such as the taskbar), the overlay
    uses `HWND_NOTOPMOST` to stay at the top of the normal band without
    erroneously gaining `WS_EX_TOPMOST`.
- The ADR-0096 foreground-topmost guard and `always_on_top` config updates are
  suppressed while `followed_window_level` is active; `self.options` continues
  to record the user's `always_on_top` preference so it is immediately restored
  once tracking stops.
- Settings-driven window recreation clears `followed_window_level` and
  `last_window_level_sync_at` so the tracking pass replays z-order on the same
  tick; model-switch recreation replays the previous followed level
  immediately before returning.

### Menu surface ownership

- The tray menu and model-window context menu own separate native menu trees.
  The dynamic `Window tracking` submenu lives only on the model-window context
  menu (which refreshes live desktop windows right before opening), so the
  tray menu never displays an empty or stale window list.
- Selecting a window from the context menu that has closed before click leaves
  existing settings untouched, surfaces a localized error notification in the
  Settings window when open, records the failure, and refreshes the menu.
- Selecting `None` in either Settings or the context menu sets `enabled = false`
  and clears target fields and offsets.

### Platform limits

- **macOS Screen Recording permission**: `kCGWindowName` is typically empty
  when Screen Recording permission has not been granted. We do not request
  Screen Recording permission for window tracking; pickers disambiguate
  empty-title windows by `(#<window_id>)`, and restart/reopen fallback matches
  by owner name (first visible window).
- **Windows elevated/protected targets**: `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)`
  can fail for higher-integrity processes; `owner_name` falls back to the
  window title in that case.
- **Linux**: outside the supported platform contract (`test_supported_platform_cfg.py`).
