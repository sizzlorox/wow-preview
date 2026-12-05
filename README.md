# WoW Preview & Switcher

A Rust desktop panel for finding, previewing, and switching between windowed World of Warcraft clients. No account setup is required.

## Run and use

Install stable Rust with Cargo (minimum Rust 1.88). On Windows, use the MSVC Rust toolchain and Visual Studio C++ Build Tools. On macOS, install the Xcode command-line tools with a macOS 14+ SDK. On Linux, use a desktop with OpenGL/EGL and the X11 or Wayland client libraries; the window-management features need an **X11 login session**.

On Ubuntu, install `libxkbcommon-x11-0`, `libegl1`, `libgl1`, and `libgl1-mesa-dri` if missing.

```sh
cargo run --locked
```

1. Start your clients in windowed or borderless mode. The default filter matches `World of Warcraft` exactly or before a delimiter, for example `World of Warcraft - …`. Change the prefix in **Settings** for other titles. A match is only a candidate, not proof that the window belongs to WoW.
2. Click a thumbnail or **Focus** to ask the OS to activate that window. Where supported, you can minimize an inactive candidate explicitly and click **Restore / focus** to bring it back. **Hide** removes an unrelated window for the current session; **Show hidden candidates** reverses that.
3. Optionally enter a key combination such as `Ctrl+Alt+1` in **Settings → Global hotkeys** and apply it. Slots are shown on cards. Existing clients keep their slots while listed; newly listed clients can take vacant slots. Check the assigned slot after closing, hiding, or opening clients. The first nine slots can have bindings; other clients are still clickable. Hotkeys are disabled by default, and registration errors are shown in the panel.
4. Change thumbnail size, refresh rate, layout, or always-on-top in **Settings**. **Hide thumbnails when no candidate is active** collapses the client list, not the entire application, so settings remain reachable. Pause previews at any time; minimizing the panel also pauses capture when the desktop reports its minimized state.

### Platform support

| Platform | Window management | Previews |
| --- | --- | --- |
| **Windows 10/11** | Win32 discovery, foreground requests, and minimize/restore. Windows can deny foreground requests; use the taskbar if that happens. | Win32 `PrintWindow`, not a desktop crop. Minimized, elevated, protected, or hardware-rendered windows can return blank or unavailable previews. Try windowed mode and matching privilege levels; do not elevate the preview app to work around restrictions. |
| **macOS 14+** | Current-Space windows only. Grant **Accessibility** in **System Settings → Privacy & Security** for switching; the app refuses ambiguous matches. Active state is inferred from the frontmost application's topmost normal window. Minimized windows are not listed or managed. | Live floating thumbnails: one borderless, non-activating panel per client, fed by a ScreenCaptureKit window stream (GPU IOSurface, no audio, capped at the preview FPS). Click **Request Screen Recording access**, then grant **Screen Recording** (or **Screen & System Audio Recording**, depending on macOS) and restart; until then thumbnails stay black and window titles are unavailable. Thumbnail coordinates use the primary display's scale. |
| **Linux X11** (Ubuntu 24.04 baseline) | EWMH window manager for activation, and ICCCM minimize support. Window-manager policy can refuse requests. | XComposite 0.2+ and a TrueColor visual. Minimized windows cannot be previewed. Without XComposite, switching still works. |
| **Linux Wayland / XWayland session** | The panel can open and explain the limitation, but discovery, switching, and hotkeys are disabled. Log in to an X11 session for these features. | Unavailable. A capture portal alone does not provide portable discovery or focus of arbitrary windows. |

### Reset or uninstall

Quit the app and delete `settings.json` to reset. If an invalid or unsupported configuration was found, the original is preserved as `settings.json.bak` before replacement; move it aside manually if saving is disabled. Neither file contains discovered titles or captures.

| Platform | Settings location |
| --- | --- |
| Windows | `%APPDATA%\wow-preview\config\settings.json` |
| macOS | `~/Library/Application Support/wow-preview/settings.json` |
| Linux | `$XDG_CONFIG_HOME/wow-preview/settings.json`, or `~/.config/wow-preview/settings.json` |

To uninstall, remove the downloaded binary or run `cargo uninstall wow-preview` if installed with `cargo install --path . --locked`. Remove the settings directory if no longer needed, and revoke macOS permissions in System Settings.

## Architecture and safety

`platform` isolates the native APIs; `app` reconciles clients by OS window identifiers and routes explicitly registered hotkeys. `ui` uses eframe/egui for a portable desktop panel, and `config` validates versioned local JSON and saves it atomically. **Platform help and local diagnostics** shows status and counts on demand; nothing is collected, uploaded, or stored from diagnostics.

The safety acceptance criteria are: no synthesized, forwarded, or broadcast input; no gameplay automation; no game memory, file, network, or process-state access; no game injection, hooks, overlays, plugins, or anti-cheat bypass; no account, character, or session extraction. All client interactions are OS window enumeration, per-window preview capture, focus, minimize, and restore. Window owner identifiers come from windowing APIs only and are not persisted. Preview pixels stay in memory and aren't written to disk. A bounded worker runs at most one capture at a time; each texture's longest edge is at most 512 pixels. A failed or slow capture does not stop the user from switching.

The desktop toolkit, hotkey backend, and Rust OS bindings used here are MIT/Apache-2.0 licensed; `atomicwrites` is MIT. eframe supports the three desktop platforms, while `global-hotkey` supports Linux on X11 only. See `Cargo.toml` and `Cargo.lock` for the selections. [Wololo](https://github.com/sizzlorox/wololo) (MIT) is used only as the development verification harness through `wololo.config.json`; no upstream code or assets are copied, and the desktop utility does not depend on Node.js.

## Verify and release

From the project checkout, use `wololo verify` with the CLI from **sizzlorox/wololo** (or run `node /path/to/that/wololo/bin/wololo.js verify`; the similarly named npm package is a different project). It runs format, Clippy, tests, and a locked debug build. The same Cargo checks run on Windows, macOS, and Linux in CI. To additionally exercise X11 discovery, distinct occluded previews, and OS state requests with ordinary windows:

```sh
xvfb-run -a env -u WAYLAND_DISPLAY XDG_SESSION_TYPE=x11 \
  cargo test --locked ordinary_x11_windows -- --ignored
```

For a manual check, give two ordinary windows titles matching the configured prefix. Confirm each card shows the correct window while overlapped, focus it via its card and hotkey, minimize/restore where available, and close it during a refresh. Repeat with mixed display scaling and with capture permission denied. With several windows open, compare CPU and memory in the OS monitor before and after pausing previews. Verify that focus changes do not type or click anything into either test window.

Tag builds (`v*`) produce per-platform binaries and `SHA256SUMS` in GitHub Actions artifacts. Verify the checksum against the file from the same run. These artifacts are not code-signed or notarized.