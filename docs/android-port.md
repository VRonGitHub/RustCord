# Android port: plan and status

This is a plan for an Android build of RustCord. It is not a working app yet.

## Status

- Branch `android-port` is based on `6bb581f`, the latest `main` commit at the time of writing.
- The Windows/Linux desktop build still passes `cargo check -p rustcord` on Linux (GTK and WebKitGTK installed).
- No Android code has been added or compiled yet. Building for Android needs the
  `aarch64-linux-android` Rust target and the Android NDK. Neither was available when this
  plan was written, so no Android build has been tried.

## What is desktop-only today

Files in `apps/rustcord/src` that use a library with no Android backend:

| Library | Used in | What it does |
| --- | --- | --- |
| `wry` (embedded WebView) | `login_view.rs`, `captcha_view.rs`, `embed_view.rs`, `app.rs`, `backend.rs` | Discord login page, captcha, embedded link previews |
| `keyring` | `accounts.rs` | Saves the login token in the OS credential store |
| `rodio` | `audio.rs`, `video_player.rs`, `ui/ss_expression.rs` | Sounds, notifications, media playback |
| `rfd` (file dialogs) | `features.rs`, `media_copy.rs`, `ui/*` | Open and save dialogs |
| `arboard` (clipboard) | `clipboard.rs`, `media_copy.rs` | Clipboard text and images |
| `windows` / `windows-sys` | `video.rs`, `tray.rs`, `hotkey.rs`, `cache.rs`, `updater.rs`, … | Windows APIs (Media Foundation, DPAPI, tray, hotkeys) |
| `gtk`, `winit` (X11), `ksni` | `linux.rs`, `tray.rs` | Linux only: GTK, X11, tray icon |
| `objc2*` | `tray.rs` | macOS only: dock badge and menu |
| `libc` | `video.rs`, `linux.rs`, `diagnostics.rs` | Process and memory helpers |

Also `egui` itself is used with the desktop window setup in `main.rs` (`eframe::NativeOptions`,
window icon, window placement in `window_place.rs`).

## Plan

1. **Gate, don't remove.** Move each desktop-only dependency behind `cfg`, keeping the
   Windows and Linux behavior unchanged. Verify with `cargo check` on Linux after each step.
2. **Add an Android entry point.** An `eframe` Android backend with the `android-activity`
   crate, and a `cdylib` target for the APK.
3. **Replace the platform services** with Android equivalents: Android Keystore for the token,
   the system file picker, the Android clipboard, notifications, and audio through Oboe or the
   Android media APIs.
4. **Login.** The WebView login is the hardest part. Options: Android `WebView` through JNI,
   or a Custom Tab that hands back the token.
5. **Touch UI.** Larger hit targets, a bottom navigation bar, and a phone-width layout.
   The current layout is built for mouse and keyboard.
6. **Build and CI.** A GitHub Actions job that builds the APK with the NDK.

## Open questions for the maintainer

- Is an Android client wanted in this project at all? `CONTRIBUTING.md` asks for an issue first
  for large changes, and this is one.
- Login approach: WebView through JNI or a Custom Tab?
- Minimum Android version.
