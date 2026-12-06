# WoW Preview

A Rust desktop panel for finding, previewing, and switching between windowed World of Warcraft clients. No account setup is required.

![The panel next to three floating thumbnails, with the active client highlighted](docs/screenshots/overview.png)

<sub>Screenshots are taken on Linux with stand-in windows titled like WoW clients and a sample WTF folder; no game art is shown. The tray menu (step 5) is drawn by the OS and is not pictured.</sub>

## Download

Get the latest build from [**Releases**](https://github.com/sizzlorox/wow-preview/releases/latest):

| Platform | Package | Install |
| --- | --- | --- |
| Windows 10/11 (x64) | `wow-preview-<version>-windows-x64.exe` (or `.zip`) | Portable; just run it. SmartScreen may warn because the build is unsigned: **More info → Run anyway**. |
| macOS 14+ (Apple silicon and Intel) | `wow-preview-<version>-macos-universal.dmg` (or `.zip`) | Drag **WoW Preview** to Applications. The app is ad-hoc signed, not notarized: right-click → **Open** the first time, or run `xattr -dr com.apple.quarantine "/Applications/WoW Preview.app"`. |
| Linux x64 (Ubuntu 24.04+, X11 session) | `wow-preview_<version>_amd64.deb` or `wow-preview-<version>-linux-x64.tar.gz` | `sudo apt install ./wow-preview_<version>_amd64.deb`, or extract the archive and run `./wow-preview`. |

Each release includes `SHA256SUMS`; check a download with `sha256sum --check --ignore-missing SHA256SUMS`.

## Build from source

Install stable Rust with Cargo (minimum Rust 1.88). On Windows, use the MSVC Rust toolchain and Visual Studio C++ Build Tools. On macOS, install the Xcode command-line tools with a macOS 14+ SDK. On Linux, use a desktop with OpenGL/EGL and the X11 or Wayland client libraries; the window-management features need an **X11 login session**.

On Ubuntu, install `libxkbcommon-x11-0`, `libegl1`, `libgl1`, and `libgl1-mesa-dri` if missing.

```sh
cargo run --locked
```

## Use

1. Start your clients in windowed or borderless mode. The default filter matches `World of Warcraft` exactly or before a delimiter, for example `World of Warcraft - …`. Change the prefix in **Settings** for other titles. A match is only a candidate, not proof that the window belongs to WoW.
2. Each client gets a floating, always-on-top thumbnail window. Left-click a thumbnail or **Focus** to ask the OS to activate that window, Ctrl+click to minimize, right-drag to move (thumbnails snap to each other), and left+right drag to resize. Where supported, you can minimize an inactive candidate explicitly and click **Restore / focus** to bring it back. **Hide** removes an unrelated window for the current session; **Show hidden candidates** reverses that.
3. Optionally enter a key combination such as `Ctrl+Alt+1` in **Settings → Hotkeys** and apply it. Slots are shown on cards. Existing clients keep their slots while listed; newly listed clients can take vacant slots. Check the assigned slot after closing, hiding, or opening clients. The first nine slots can have bindings; other clients are still clickable. Hotkeys are disabled by default, and registration errors are shown in the panel. If a combination is reported as already in use, another app or another running WoW Preview (check the tray) holds it.

   <img src="docs/screenshots/settings-hotkeys.png" alt="Settings, Hotkeys tab with Ctrl+Alt+1 to 3 bound" width="300">

4. In **Settings → Thumbnails**, change size, opacity, refresh rate, labels, and the active-client highlight colour and width; changes preview live and persist on **Apply**. **Behavior** covers hiding the active client's thumbnail, hiding thumbnails when no client is focused, locking positions, always-on-top for the panel, and **Minimize inactive clients when switching** (after a thumbnail click, hotkey, or **Focus**, the other listed clients are minimized; minimized clients show no live thumbnail, and this is unavailable on macOS). **Hide thumbnails** in the header hides all floating thumbnails at once.

   <img src="docs/screenshots/settings-thumbnails.png" alt="Settings, Thumbnails tab" width="300"> <img src="docs/screenshots/settings-behavior.png" alt="Settings, Behavior tab" width="300">

5. A tray icon gives you **Show/Hide panel**, **Show/Hide thumbnails**, and **Quit**. On Windows and Linux, left-clicking the icon shows the panel; on macOS, clicking opens the menu. In **Behavior**, turn on **Minimize this panel to the system tray** so minimizing the panel removes it from the taskbar/Dock while thumbnails and hotkeys keep working, and **Start with this panel in the system tray** to launch hidden. On Linux the tray needs a StatusNotifierItem host (KDE, XFCE and most panels include one; on GNOME use the AppIndicator extension). Without a host these options are disabled. If the host goes away, the panel reappears.
6. **Settings → Sync** copies game and addon settings from one WoW account to the others in the same install, so every client starts with the same keybindings, account-wide macros, interface options, Edit Mode layouts, and chosen addons' settings. Enter or **Find automatically** the World of Warcraft folder (or a version folder such as `_retail_`, or its `WTF` folder); it is remembered. Pick the account to copy from, the accounts to copy to, the settings, and under **Addon settings** the addons whose account-wide `SavedVariables` you want shared. Skip addons that record per-character data (bags, alts, auctions), because copying replaces that data. Each account needs one login first so its folder exists. Copying is only enabled when no matching client is listed or hidden and you confirm that all clients are closed, because clients rewrite these files on exit. By default it also sets `synchronizeSettings`, `synchronizeConfig`, `synchronizeBindings`, and `synchronizeMacros` to `0` in that version's `Config.wtf`, because Blizzard's servers keep their own copy of these settings and can restore it at login; this also stops them syncing between computers. Every replaced or created file is backed up first under `WTF/wow-preview-backups/`; **Backups** can restore or delete each copy. Addons with profiles (AceDB) may ask each new character to pick the shared profile once. Switch to **Characters** to copy per-character settings instead: character-specific keybindings and macros, character options, the active Edit Mode layout, moved frame positions, chat windows, click bindings, the enabled-addons list (`AddOns.txt`), and chosen addons' per-character `SavedVariables`. WoW names character folders only by realm and character, so you pick the pairs: choose the character to copy from, and the panel ticks the character each other account played last (the newest file the game saved in its folder), which you can change. Each character needs one login and logout first. Copies keep the target files' times, so this suggestion still works afterwards.

   <img src="docs/screenshots/sync-accounts.png" alt="Sync tab copying from one account to the others" width="300"> <img src="docs/screenshots/sync-addons.png" alt="Choosing addon settings and confirming clients are closed" width="300">

   <img src="docs/screenshots/sync-backups.png" alt="Result banner and the Backups list with Restore and Delete" width="300"> <img src="docs/screenshots/sync-characters.png" alt="Characters mode with the last played character on each account ticked" width="300">

### Platform support

**Platform help and local diagnostics** at the bottom of the panel shows what works on the current system:

<img src="docs/screenshots/platform-help.png" alt="Platform help and local diagnostics expanded on Linux" width="300">

| Platform | Window management | Previews |
| --- | --- | --- |
| **Windows 10/11** | Win32 discovery, foreground requests, and minimize/restore. Windows can deny foreground requests; use the taskbar if that happens. | Live DWM thumbnails composited by the GPU in floating, always-on-top windows, not a desktop crop. Minimized windows show no live image; protected windows can appear blank. |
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

To uninstall, remove the downloaded binary or run `cargo uninstall wow-preview` if installed with `cargo install --path . --locked`. Remove the settings directory if no longer needed, and revoke macOS permissions in System Settings. If you used **Sync**, restore its backups first if you want the original WoW settings back (including the server-sync lines in `Config.wtf`), then delete `WTF/wow-preview-backups/`.

## Architecture and safety

`platform` isolates the native APIs; `app` reconciles clients by OS window identifiers and routes explicitly registered hotkeys. `ui` uses eframe/egui for a portable desktop panel, and `config` validates versioned local JSON and saves it atomically. **Platform help and local diagnostics** shows status and counts on demand; nothing is collected, uploaded, or stored from diagnostics.

The safety acceptance criteria are: no synthesized, forwarded, or broadcast input; no gameplay automation; no game memory, network, or process-state access; no game file access except the user-started settings copy in **Settings → Sync**, which only reads and writes the selected settings files in the chosen `WTF` folder (with backups) while clients are closed, and shows account and character folder names only inside the panel without storing them; no game injection, hooks, in-game overlays, plugins, or anti-cheat bypass; no account, character, or session extraction. All client interactions are OS window enumeration, OS-composited thumbnails (DWM, XComposite, ScreenCaptureKit) shown in separate desktop windows outside the game, focus, minimize, and restore. Window owner identifiers come from windowing APIs only and are not persisted. Thumbnail pixels stay on the GPU or in memory and aren't written to disk. Refresh is damage-driven and capped at the configured rate; a failed thumbnail does not stop the user from switching.

The desktop toolkit, hotkey backend, and Rust OS bindings used here are MIT/Apache-2.0 licensed; `atomicwrites` is MIT. eframe supports the three desktop platforms, while `global-hotkey` supports Linux on X11 only. See `Cargo.toml` and `Cargo.lock` for the selections. [Wololo](https://github.com/sizzlorox/wololo) (MIT) is used only as the development verification harness through `wololo.config.json`; no upstream code or assets are copied, and the desktop utility does not depend on Node.js.

## Verify and release

From the project checkout, use `wololo verify` with the CLI from **sizzlorox/wololo** (or run `node /path/to/that/wololo/bin/wololo.js verify`; the similarly named npm package is a different project). It runs format, Clippy, tests, and a locked debug build. The same Cargo checks run on Windows, macOS, and Linux in CI. To additionally exercise X11 discovery, distinct occluded previews, and OS state requests with ordinary windows:

```sh
xvfb-run -a env -u WAYLAND_DISPLAY XDG_SESSION_TYPE=x11 \
  cargo test --locked ordinary_x11_windows -- --ignored
```

For a manual check, give two ordinary windows titles matching the configured prefix. Confirm each thumbnail shows the correct window while overlapped, focus it via its thumbnail, card, and hotkey, minimize/restore where available, and close it during a refresh. Repeat with mixed display scaling and with capture permission denied. With several windows open, compare CPU and memory in the OS monitor at different refresh rates. Verify that focus changes do not type or click anything into either test window.

To publish a release, bump `version` in `Cargo.toml` (and run `cargo check` to update `Cargo.lock`), and merge to `main`: every push to `main` creates the `v<version>` tag and releases it if that version isn't published yet, and does nothing otherwise. You can also run the **Release** workflow from the Actions tab or push the tag yourself. `.github/workflows/release.yml` checks that the tag matches `Cargo.toml`, runs the tests, builds the packages with `.github/scripts/package.sh` on Windows, macOS and Linux, uploads them with `SHA256SUMS` to a draft release, and publishes it. Versions containing `-` (for example `0.2.0-rc.1`) become pre-releases. Pull requests that change the packaging run the same builds as a dry run and keep the packages as workflow artifacts. Packages are not code-signed or notarized.