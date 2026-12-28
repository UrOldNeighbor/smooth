# Smooth 0.6.0 · custom v29

An unofficial Windows desktop experiment based on [Smooth](https://github.com/fursonek/smooth). I developed this version with DeepSeek through OpenCode. Codex reviewed the changes, checked builds and helped prepare smaller branches. See the [original README](README.upstream.md) and [contribution guide](CONTRIBUTING.md).

[Original v29 source](https://github.com/UrOldNeighbor/smooth/tree/3e5b6c2a8cfd1c26be93614b04a14668e25d9585) · [Review branches](#review-branches)

## What changes in v29

| Area | Difference from upstream 0.6.0 | Related work |
|---|---|---|
| M1 [Start height](crates/shell/src/views/start.rs) | Size Start automatically or reserve 1–10 pinned rows. Recent and All apps share the scrolling area. | [#1068](https://github.com/fursonek/smooth/pull/1068) [#874](https://github.com/fursonek/smooth/issues/874) |
| M2 [Folder storage](crates/core/src/config.rs) | Store named folders and their ordered app IDs alongside individual pins. | [#443](https://github.com/fursonek/smooth/pull/443) [#1150](https://github.com/fursonek/smooth/pull/1150) |
| M3 [Drag and drop](crates/shell/src/start_drag.rs) | Move pins, drop one app onto another to create a folder and move apps between groups. | [#443](https://github.com/fursonek/smooth/pull/443) |
| M4 [Folder transitions](crates/shell/src/folder_motion.rs) | Animate opening and closing, dim and blur background items and guard background clicks during the transition. | [#443](https://github.com/fursonek/smooth/pull/443) |
| M5 [Folder previews](crates/shell/src/views/start.rs) | Show up to nine miniature icons and animate preview changes. | [#443](https://github.com/fursonek/smooth/pull/443) |
| M6 [Folder names](crates/shell/src/input.rs) | Edit the folder title in place. | [#1150](https://github.com/fursonek/smooth/pull/1150) |
| M7 [Windows import](crates/shell/src/start_import.rs) | Read Windows Start pins and folders on demand, merge or replace them in Smooth and undo an import. | [#1188](https://github.com/fursonek/smooth/pull/1188) [#936](https://github.com/fursonek/smooth/pull/936) |
| M8 [Tray layout](crates/shell/src/views/bar.rs) | Separate pinned and background entries, order them independently and place pins between weather and network controls. | [#1031](https://github.com/fursonek/smooth/pull/1031) [#1107](https://github.com/fursonek/smooth/pull/1107) [#1006](https://github.com/fursonek/smooth/issues/1006) |
| M9 [Tray startup](crates/platform/src/tray.rs) | Repeat registration at startup and change how Smooth handles the [Explorer taskbar](crates/platform/src/taskbar.rs). | [#1194](https://github.com/fursonek/smooth/pull/1194) [#676](https://github.com/fursonek/smooth/issues/676) |
| M10 [Night light](crates/platform/src/nightlight.rs) | Toggle the filter from Quick settings and watch for external changes. | [#680](https://github.com/fursonek/smooth/pull/680) [#411](https://github.com/fursonek/smooth/issues/411) |
| M11 [Account picture](crates/platform/src/image.rs) | Load the Windows account image with an initial as fallback. | [#1068](https://github.com/fursonek/smooth/pull/1068) [#766](https://github.com/fursonek/smooth/pull/766) |
| M12 [Icon edges](crates/platform/src/apps.rs) | Change shell bitmap alpha handling and icon extraction fallbacks for EXE, DLL and ICO sources. | [#987](https://github.com/fursonek/smooth/issues/987) |
| M13 [Glass shadows](crates/compose/src/glass.rs) | Reduce contact intensity and vertical offset and use a quadratic falloff. | [#958](https://github.com/fursonek/smooth/pull/958) |
| M14 [Language](crates/core/src/lang/ru.txt) | Add Russian strings for new controls and adjust wording. Other locales still need native review. | [#144](https://github.com/fursonek/smooth/issues/144) |
| M15 [Supporting changes](crates/shell/src/state.rs) | Carry new settings, migrations, transient interaction state and platform dependencies. See the [workspace manifest](Cargo.toml). | [#936](https://github.com/fursonek/smooth/pull/936) |

## Layout examples

These are offline renders from Smooth's `--render` mode with sample data. A temporary fixture set the row count and folder contents and disabled account photo loading. They illustrate layouts only. They cannot demonstrate motion, live input or Explorer integration.

| One row | Six rows |
|---|---|
| ![One row](docs/v29/one.png) | ![Six rows of available space](docs/v29/six.png) |

| Folder preview with six apps | Settings for fixed height and import |
|---|---|
| ![Tools folder](docs/v29/folder.png) | ![Start and search controls](docs/v29/rows.png) |

![Two pinned tray icons between weather and network](docs/v29/tray.png)

## Review branches

Each change was checked on the exact base shown on 28 December 2026. PR-based branches include the respective contributor's history and depend on that work. They may conflict with each other. The full v29 implementation differs from these smaller experiments.

| Branch | Scope | Base | Base SHA | Change |
|---|---|---|---|---|
| [feature/folder-preview](https://github.com/UrOldNeighbor/smooth/tree/feature/folder-preview) | Preview grid only, on 0.5.0 | [#443](https://github.com/fursonek/smooth/pull/443) | [a5141804d704b34d8ac9929f8585ee466ef3feea](https://github.com/UrOldNeighbor/smooth/commit/a5141804d704b34d8ac9929f8585ee466ef3feea) | [0e3fd09a5c](https://github.com/UrOldNeighbor/smooth/commit/0e3fd09a5c24976a5d2a91d652286b700930e18b) |
| [feature/shadow-softness](https://github.com/UrOldNeighbor/smooth/tree/feature/shadow-softness) | Opt-in falloff profile | [#958](https://github.com/fursonek/smooth/pull/958) | [941d742ed23a167e86f9aaf4841dda413e811ff7](https://github.com/UrOldNeighbor/smooth/commit/941d742ed23a167e86f9aaf4841dda413e811ff7) | [8f01dccd31](https://github.com/UrOldNeighbor/smooth/commit/8f01dccd31a8b7f1c98c2c42a11485e310d101e3) |
| [feature/start-height](https://github.com/UrOldNeighbor/smooth/tree/feature/start-height) | Auto and fixed rows | main · 0.6.0 | [f8599a83c7216d11eca02cb884f4af203839281f](https://github.com/UrOldNeighbor/smooth/commit/f8599a83c7216d11eca02cb884f4af203839281f) | [132af26f8b](https://github.com/UrOldNeighbor/smooth/commit/132af26f8b12aa8eda10441445acbc240b0f1ff4) |
| [feature/start-import-undo](https://github.com/UrOldNeighbor/smooth/tree/feature/start-import-undo) | One-time copy and guarded undo | [#936](https://github.com/fursonek/smooth/pull/936) | [7fe4c29d3699790c2aca28d86a6f26e7c83279fa](https://github.com/UrOldNeighbor/smooth/commit/7fe4c29d3699790c2aca28d86a6f26e7c83279fa) | [1ed07a9031](https://github.com/UrOldNeighbor/smooth/commit/1ed07a903188732306f4f8b771811618d42c9006) |
| [feature/tray-background-order](https://github.com/UrOldNeighbor/smooth/tree/feature/tray-background-order) | Independent order in Quick settings | [#1031](https://github.com/fursonek/smooth/pull/1031) | [6261b61f72d4430fe026b295b4bb512c14ce6e4c](https://github.com/UrOldNeighbor/smooth/commit/6261b61f72d4430fe026b295b4bb512c14ce6e4c) | [6ef8505d68](https://github.com/UrOldNeighbor/smooth/commit/6ef8505d6803fab0e3001e1632a68d5e4ad8fbc5) |
| [feature/tray-status-island](https://github.com/UrOldNeighbor/smooth/tree/feature/tray-status-island) | Optional placement, separate by default | main · 0.6.0 | [f8599a83c7216d11eca02cb884f4af203839281f](https://github.com/UrOldNeighbor/smooth/commit/f8599a83c7216d11eca02cb884f4af203839281f) | [be92ddaf2d](https://github.com/UrOldNeighbor/smooth/commit/be92ddaf2db0be79ae51fe372505c69cf231bb92) |
| [fix/icon-alpha](https://github.com/UrOldNeighbor/smooth/tree/fix/icon-alpha) | Experimental channel bounds only | main · 0.6.0 | [f8599a83c7216d11eca02cb884f4af203839281f](https://github.com/UrOldNeighbor/smooth/commit/f8599a83c7216d11eca02cb884f4af203839281f) | [abf6b6ccff](https://github.com/UrOldNeighbor/smooth/commit/abf6b6ccff302528b3529a9c5d6d823227d4af63) |

## Build and verification

Use Windows, Rust with the MSVC toolchain, Visual Studio C++ Build Tools and the Windows SDK. The checks used Rust 1.100.0. From a fresh clone run

```powershell
git switch custom-v29
cargo test --workspace --locked
cargo build --profile fast --locked -p smooth-shell
```

The executable is `target/fast/smooth.exe`. For a release build use `cargo build --release --locked -p smooth-shell`. Upstream downloads and update links refer to official Smooth. This fork distributes source only.

* Full v29 passed the fast build and workspace tests (311 passed, 3 ignored). Formatting checks reported differences. Clippy stopped on two public raw-pointer diagnostics in smooth-compose. The archived implementation is preserved as written.
* All seven smaller changes passed clean-base patch application, formatting, workspace Clippy, workspace tests and release builds in the earlier Windows checks. Those results apply to the individual commits.
* Live desktop behavior still needs review. Use a disposable Windows profile or VM with no other Smooth instance for `--try`. Running a shell can affect Explorer and taskbar visibility.

## Known limits

* Test scrolling, drag cancellation, focus, long translations and different display scales before relying on these changes. Motion and idle power have not been benchmarked.
* Windows Start data and Night light state can change across OS builds. Import can skip unavailable apps and local backups can retain personal settings. Test with disposable pins. The watcher adds a worker and retry logic.
* Repeated tray registration can disturb existing icons. Check multiple icons per app, startup order and Explorer restarts. The combined layout in v29 is fixed.
* Applying alpha twice can darken edges. Fallback icon indices can select the wrong image. The smaller experiment only bounds invalid channels. The packaged-app background in [#987](https://github.com/fursonek/smooth/issues/987) is a separate issue.
* The original license files and crate licenses apply. See [workspace metadata](Cargo.toml) and the [upstream licensing notes](README.upstream.md).
