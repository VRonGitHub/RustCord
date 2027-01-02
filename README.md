<div align="center">

<img src="apps/rustcord/assets/rustcord.svg" width="128" alt="RustCord logo">

# RustCord

**A lightweight, native Discord client for Windows, Linux and macOS, written in Rust.**<br>
No Electron, no browser engine: one small program that looks and feels like Discord.

<a href="#downloads">📦 Downloads</a> •
<a href="#highlights">⚡ Highlights</a> •
<a href="#showcase">✨ Showcase</a> •
<a href="#benchmarks">📊 Benchmarks</a> •
<a href="#quick-start">🛠️ Quick Start</a> •
<a href="#features">📋 Features</a> •
<a href="#rencord">🧩 Rencord</a> •
<a href="#architecture">🏗️ Architecture</a> •
<a href="#faq">❓ FAQ</a>

[![Release](https://img.shields.io/github/v/release/VRonGitHub/RustCord?label=release&color=5865F2)](https://github.com/VRonGitHub/RustCord/releases)
[![Downloads](https://img.shields.io/github/downloads/VRonGitHub/RustCord/total?color=3ba55c)](https://github.com/VRonGitHub/RustCord/releases)
[![Stars](https://img.shields.io/github/stars/VRonGitHub/RustCord?style=flat&logo=github&color=f0b232)](https://github.com/VRonGitHub/RustCord/stargazers)
![Rust](https://img.shields.io/badge/rust-1.98%2B-e67e22?logo=rust)
![UI](https://img.shields.io/badge/ui-egui%20%2F%20Direct3D%20%26%20OpenGL-eb459e)
![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS%20(experimental)-0078d6)
[![License](https://img.shields.io/badge/license-PolyForm%20Noncommercial-ed4245)](LICENSE)

<a href="https://rustcord.app/donate"><img src="docs/donate.svg" height="48" alt="Donate to RustCord"></a>

<sub>Donations fund RustCord's development. <a href="https://rustcord.app/donate">See the goal and who has donated.</a></sub>

<img src="docs/screenshots/chat.webp" width="900" alt="RustCord in Discord's Dark theme: a server's chat with a picture and reactions, the channels and a voice call on the left, the members on the right">

</div>

> [!WARNING]
> **Discord can suspend your account for using RustCord.** It is unofficial and not made or
> endorsed by Discord, and third-party clients are against Discord's Terms of Service. Some
> accounts have been signed out everywhere and disabled right after logging in, sending a friend
> request, blocking someone or joining a server. Usually an email from Discord then asks for a
> new password, and changing it gives the account back, but there's no guarantee. Don't use an
> account you can't afford to lose.
> [What to do if it happens](#suspended)

<a id="downloads"></a>
## 📦 Downloads

Download RustCord from its website, **[rustcord.app](https://rustcord.app/download)**, or
from the [Releases](https://github.com/VRonGitHub/RustCord/releases) page, which has every
file and checksum. Only download it from those two: other sites that offer it, such as
rustcord.net, are fakes, and that one spreads malware.

Releases from 0.4.48 on can't be changed once published and come with GitHub's release
attestation, so with the [GitHub CLI](https://cli.github.com) you can check that a file is
exactly the one published here:

```sh
gh release verify-asset v<version> <file> -R VRonGitHub/RustCord
```

Betas (such as 0.4.50-beta.1) are GitHub pre-releases: early builds of the next version, which
can have bugs. An installed RustCord only updates to them with **Settings → About → Get beta
updates** on, and the next full release replaces a beta either way.

### 🪟 Windows

Windows 10 (1903 or newer) or Windows 11. No administrator rights needed.

#### Option 1 — The installer

Download **`RustCordSetup-<version>.exe`** from
[Releases](https://github.com/VRonGitHub/RustCord/releases/latest) and run it.
On Windows on ARM, use **`RustCordSetup-<version>-arm64.exe`**.

- The installer isn't code-signed, so SmartScreen may warn the first time: **More info → Run anyway**.
- RustCord then keeps itself up to date (turn that off in **Settings → About**). Running a newer
  installer updates it too, and your settings and login stay.
- To check your download against its `.sha256` file, in PowerShell:

  ```powershell
  (Get-FileHash -Algorithm SHA256 .\RustCordSetup-<version>.exe).Hash
  ```

#### Option 2 — Scoop

With [Scoop](https://scoop.sh), in PowerShell:

```powershell
scoop bucket add rustcord https://github.com/VRonGitHub/RustCord
scoop install rustcord/rustcord
```

Scoop keeps that copy up to date, with `scoop update rustcord`.

### 🐧 Linux (experimental)

Needs a 64-bit distribution from 2022 or newer (Ubuntu 22.04+, Debian 12+, Fedora 36+, Arch…).

#### Step 1 — Install WebKitGTK 4.1

The login page needs it:

```sh
sudo apt install libwebkit2gtk-4.1-0   # Ubuntu / Debian
sudo dnf install webkit2gtk4.1         # Fedora
sudo pacman -S webkit2gtk-4.1          # Arch
```

#### Step 2 — Install RustCord

**AppImage.** Download **`RustCord-<version>-linux-x86_64.AppImage`** from
[Releases](https://github.com/VRonGitHub/RustCord/releases/latest) (on ARM64,
**`RustCord-<version>-linux-aarch64.AppImage`**), make it executable and start it:

```sh
chmod +x RustCord-<version>-linux-x86_64.AppImage
./RustCord-<version>-linux-x86_64.AppImage
```

It uses the system's WebKitGTK 4.1 from step 1 and the system's GStreamer. It doesn't install
itself in the app menu or update itself: replace the file with a newer release to update. Check
it first with `sha256sum -c RustCord-<version>-linux-x86_64.AppImage.sha256`.

**Tarball with `install.sh`.** Download **`RustCord-<version>-linux-x86_64.tar.gz`** from
[Releases](https://github.com/VRonGitHub/RustCord/releases/latest), unpack it and run
`install.sh`. On ARM64, use **`RustCord-<version>-linux-aarch64.tar.gz`** and `aarch64` in
place of `x86_64` below. The script installs RustCord for your account only (no root) and adds
it to your app menu:

```sh
tar -xzf RustCord-<version>-linux-x86_64.tar.gz
cd RustCord-<version>-linux-x86_64
./install.sh
```

- RustCord installed this way keeps itself up to date (turn that off in **Settings → About**).
- `./install.sh --uninstall` removes it again.
- To check your download first:

  ```sh
  sha256sum -c RustCord-<version>-linux-x86_64.tar.gz.sha256
  ```

#### Flatpak (built from this repository)

The Flatpak manifest is `packaging/flatpak/app.rustcord.RustCord.yaml`. RustCord isn't on
Flathub, but it can be built and installed locally, or exported as a single-file bundle. Its
runtime brings WebKitGTK 4.1 and GStreamer, so step 1 isn't needed.

```sh
flatpak install --user flathub org.gnome.Platform//50 org.gnome.Sdk//50 org.freedesktop.Sdk.Extension.rust-stable//25.08 org.freedesktop.Sdk.Extension.llvm22//25.08
flatpak-builder --user --install --force-clean build-flatpak packaging/flatpak/app.rustcord.RustCord.yaml
flatpak run app.rustcord.RustCord
```

To make a bundle to share:

```sh
flatpak-builder --user --force-clean --repo=flatpak-repo build-flatpak packaging/flatpak/app.rustcord.RustCord.yaml
flatpak build-bundle flatpak-repo RustCord-<version>-linux-x86_64.flatpak app.rustcord.RustCord
```

Like the AppImage, it doesn't update itself (RustCord's updater only replaces the `install.sh`
copy); a Flatpak installed from a repository is updated by `flatpak update`.
The build needs flatpak-builder 1.4 or newer, and the internet: it downloads the Rust crates
`Cargo.lock` names.

#### On Arch: the AUR instead

Instead of steps 1 and 2, you can install
[`rustcord-bin`](https://aur.archlinux.org/packages/rustcord-bin), which a member of the
community packs from this download, with your AUR helper (it brings WebKitGTK along):

```sh
yay -S rustcord-bin
```

A copy from a package manager is updated by the package manager instead of by RustCord.

#### Good to know

- **Your login** is kept in your desktop's keyring (GNOME Keyring or KDE Wallet). Some desktops,
  such as Lubuntu's, don't run one: `install.sh` says so, and without one RustCord asks you to
  log in at every start. On Ubuntu/Debian this fixes it, after logging out and back in:

  ```sh
  sudo apt install gnome-keyring libpam-gnome-keyring
  ```

- **What works:** chat, voice and video calls, Go Live and nearly everything else. Push to Talk and
  the other keybinds work in every app on an X11 desktop; on a Wayland one only while a RustCord
  window has the keyboard. The game
  overlay is new on Linux: it shows over games under X11 or XWayland while a compositor runs (turn
  it on in **Settings → Game Overlay**). On a Wayland desktop RustCord runs through XWayland.
  Without it RustCord starts as a Wayland window, but Discord's login page and web players need
  XWayland.
- **Spell checking** uses the system's Hunspell dictionaries (for example `hunspell-fr`,
  `hunspell-en_us`), found for your system language plus English; words added with "Add to
  Dictionary" are kept in RustCord's config folder (`dictionary.txt`).
- **Videos** need GStreamer's Good plugins and a decoder for H.264, for example Libav's (most GIFs
  play without them too):

  ```sh
  sudo apt install gstreamer1.0-plugins-good gstreamer1.0-libav        # Ubuntu / Debian
  sudo dnf install gstreamer1-plugins-good gstreamer1-plugin-openh264  # Fedora
  sudo pacman -S gst-plugins-good gst-libav                            # Arch
  ```

- **The camera** (any Video4Linux webcam, `/dev/video*`) needs GStreamer's Good plugins:

  ```sh
  sudo apt install gstreamer1.0-plugins-good   # Ubuntu / Debian
  sudo dnf install gstreamer1-plugins-good     # Fedora
  sudo pacman -S gst-plugins-good              # Arch
  ```

  One app uses a webcam at a time: if it doesn't open, close the other one.
- **Go Live** asks your desktop which screen or window to share (its screen-sharing portal, with
  PipeWire) and needs GStreamer's PipeWire plugin:

  ```sh
  sudo apt install gstreamer1.0-pipewire   # Ubuntu / Debian
  sudo dnf install pipewire-gstreamer      # Fedora
  sudo pacman -S gst-plugin-pipewire       # Arch
  ```

  It encodes on NVIDIA (NVENC) and Intel or AMD (VA-API) graphics when GStreamer's plugins for
  them are installed (`gstreamer1.0-plugins-bad` on Ubuntu/Debian), and on the processor
  otherwise. On an X11 desktop it can also share a whole screen directly, with GStreamer's Good
  plugins. The stream's sound comes from your other applications through PulseAudio's client
  library (`libpulse0`, `pulseaudio-libs` or `libpulse`, which desktops install anyway, also with
  PipeWire); RustCord starts without it, and a share then has no sound. Options → Stream Audio
  in the Go Live window limits the sound to the applications you choose, also while you're live.
- **The tray icon:** RustCord has a notification-area icon, and closing the window leaves it
  running there, as Discord does (turn that off in System → General → Minimize RustCord to
  System Tray). KDE, XFCE and Cinnamon show the icon out of the box; on GNOME, install the
  AppIndicator extension first.
- Linux support is still new, so please [report problems](https://github.com/VRonGitHub/RustCord/issues).

### 🍎 macOS (experimental)

One app for Apple Silicon and Intel Macs, macOS 11 or newer.

#### Step 1 — Install RustCord

Download **`RustCord-<version>-macos-universal.dmg`** from
[Releases](https://github.com/VRonGitHub/RustCord/releases/latest), open it and drag RustCord
into Applications.

- RustCord in Applications keeps itself up to date (turn that off in **Settings → About**). One
  started straight from the disk image doesn't.
- To check your download first:

  ```sh
  shasum -a 256 -c RustCord-<version>-macos-universal.dmg.sha256
  ```

#### Step 2 — Allow the first start

RustCord isn't notarized by Apple, so macOS blocks the first start: try to open it once, then
choose **System Settings → Privacy & Security → Open Anyway**. Or in Terminal:

```sh
xattr -dr com.apple.quarantine /Applications/RustCord.app
```

#### Good to know

- After an update macOS may ask whether RustCord can use its saved login in your Keychain:
  **Always Allow**. It asks for the microphone in your first call.
- **What works:** chat, voice calls, Go Live screen sharing (macOS 12.3 or newer, with sound from
  macOS 13 on), Rich Presence and the unread badge on the Dock icon. Video attachments and desktop
  notifications aren't on macOS yet. The camera is experimental: turn it on in **Settings →
  Experimental → Cameras on macOS** (macOS asks for camera access the first time). The game
  overlay is new on macOS: turn it on in **Settings → Game Overlay**.
- Push to Talk and the other keybinds work in every app once RustCord is allowed in **System
  Settings → Privacy & Security → Input Monitoring**, and until then while a RustCord window has the
  keyboard.
- To share your screen on macOS 14 or newer, nothing has to be allowed first: macOS itself asks what
  to share. On macOS 12.3 and 13, allow RustCord in **System Settings → Privacy & Security → Screen
  Recording** and restart it. An update can make macOS ask again.
- macOS support is still new, so please [report problems](https://github.com/VRonGitHub/RustCord/issues).

<a id="highlights"></a>
## ⚡ Highlights

- 🪶 **Light:** one native process, idling around 50 MB of RAM in the background on Windows and well under 1% CPU.
- 🚀 **Fast:** your servers are on screen about a third of a second after you start it.
- 🎨 **Looks like Discord:** Discord's layout, icons, font, colours, Nitro gradient themes and menus, rebuilt natively.
- 🎙️ **Voice, video and Go Live:** calls with noise suppression and echo cancellation, camera, screen sharing up to 60 fps, soundboard.
- 🧩 **Rencord:** a built-in mod system with ports of popular Vencord plugins, plus Vencord/BetterDiscord themes.
- 🤖 **For AI apps:** Claude, Codex and others can read, write and do nearly everything else in RustCord for you, once you turn that on and let them in ([how to connect one](docs/ai-apps.md)).
- 🔒 **Private:** no telemetry, no tracking calls, your token stays in your system's credential store.
- 🖥️ **Windows, Linux and macOS:** a Windows installer (or Scoop), and experimental Linux and macOS builds.

<a id="showcase"></a>
## ✨ Showcase

<table>
  <tr>
    <td width="50%" valign="top"><img src="docs/screenshots/voice.webp" alt="A call in the Neon Nights theme: a friend's game stream on the stage and everyone in the call below it"><br><sub><b>Voice, video and Go Live:</b> watch your friends' streams, or share your own screen at up to 60 fps</sub></td>
    <td width="50%" valign="top"><img src="docs/screenshots/overlay.webp" alt="A game with RustCord's overlay on it: who is in the call and who is talking, and a message from a friend"><br><sub><b>Game overlay:</b> the call, chat and notifications over your game, nothing added to the game</sub></td>
  </tr>
  <tr>
    <td width="50%" valign="top"><img src="docs/screenshots/deleted.webp" alt="A chat in the Sunset theme: a deleted message, still readable in red, and an edited one with its old text above the new"><br><sub><b>Rencord plugins:</b> MessageLogger keeps deleted and edited messages readable, one of more than 90 plugins</sub></td>
    <td width="50%" valign="top"><img src="docs/screenshots/own-theme.webp" alt="A server's chat in a theme made of teal, blue and pink, with the colour themes from RustCord's settings in front of it"><br><sub><b>Your own theme:</b> every Nitro theme, or one from up to five colours of your own</sub></td>
  </tr>
  <tr>
    <td width="50%" valign="top"><img src="docs/screenshots/macos.webp" alt="A server's chat in the macOS look: a see-through window, and a server icon that grows under the pointer like in the Dock"><br><sub><b>Another look:</b> the macOS look, with a see-through window and a Dock for your servers</sub></td>
    <td width="50%" valign="top"><img src="docs/screenshots/music.webp" alt="A direct message in the Forest theme: the friend's profile with the game they are playing on the right, the Spotify controller at the bottom left"><br><sub><b>Music and games:</b> a Spotify controller, Listen Along, and what your friends are playing</sub></td>
  </tr>
  <tr>
    <td width="50%" valign="top"><img src="docs/screenshots/poll.webp" alt="A server's chat in the Strawberry Lemonade theme: a poll with four answers and their votes, and a message that mentions you"><br><sub><b>All of chat:</b> polls, bots with their buttons, threads, forums, slash commands</sub></td>
    <td width="50%" valign="top"><img src="docs/screenshots/language.webp" alt="RustCord in Japanese in the Midnight Blurple theme, with the list of languages and their flags in front"><br><sub><b>Your language:</b> menus and settings in all 32 of Discord's languages</sub></td>
  </tr>
</table>

<sub>Screenshots of RustCord itself, with an invented community and no account ([credits](docs/screenshots/CREDITS.md)).</sub>

<a id="benchmarks"></a>
## 📊 Benchmarks

Measured with RustCord 0.4.36 (release build) on Windows 11, logged in to a real account:

| | RustCord |
| --- | --- |
| Processes | **1** (plus WebView2 only while you log in) |
| RAM, idle in the background | **~50 MB** working set, ~250 MB private |
| RAM, idle on Linux (0.4.54, measured by a user) | ~105 MB of its own, ~245 MB resident with the libraries it maps |
| CPU, idle | **0.2–1 %** of one core |
| Account on screen after start | **~0.35 s** |
| Download (0.4.61) | **81 MB** on Windows (stored uncompressed, so antivirus programs see what it is), about 35 MB on Linux and 63 MB on macOS |

What 0.4.59 changed, measured in demo mode with 130 servers and messages arriving all the time
(Windows 11, i5-8400, GTX 1060; CPU in percent of one core, memory as reserved):

| | 0.4.58 | 0.4.59 |
| --- | --: | --: |
| Looking at a busy chat | 10.0 %, 223 MB | **2.5 %, 177 MB** |
| Scrolling the chat | 20.9 % | **12.2 %** |
| GIFs playing | 8.9 % | **2.7 %** |
| Watching a 1080p stream at 60 fps | 60 %, 264 MB | **7.5 %, 182 MB** |
| Playing a 1080p video at 60 fps | 184 %, 359 MB | **18.5 %, 340 MB** |

The official app and Electron-based clients run a full Chromium browser with several processes.
Compare them yourself in Task Manager, or open RustCord's **Settings → Process Viewer**, which
shows what RustCord uses, live.

<a id="quick-start"></a>
## 🛠️ Quick Start (build from source)

RustCord builds on Windows with Rust 1.98 or newer and the MSVC toolchain (Rust's default there).

### Step 1 — Install the tools

Once, in PowerShell:

```powershell
winget install -e --id Rustlang.Rustup
winget install -e --id Git.Git
winget install -e --id Kitware.CMake
winget install -e --id LLVM.LLVM
winget install -e --id NASM.NASM
winget install -e --id Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

- [Rust](https://rustup.rs). Already have it? Run `rustup update`.
- [Git](https://git-scm.com), to get the code.
- [CMake](https://cmake.org), which builds Opus, the voice codec, and BoringSSL. The copy that
  comes with the Build Tools isn't enough: the build only finds the one in a full Visual Studio.
- [LLVM](https://llvm.org) and [NASM](https://nasm.us), for BoringSSL: the TLS library that
  RustCord's connection to Discord is made with, so that it looks like the browser it names. LLVM
  gives its Rust bindings (libclang), NASM its assembly.
- The [Visual Studio C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)
  with the "Desktop development with C++" workload: Rust links with them, and they compile Opus
  and OpenH264. Visual Studio with that workload works too.

NASM's installer doesn't add it to PATH, so add it (it installs for your user, in
`%LOCALAPPDATA%\bin\NASM`; older versions in `%ProgramFiles%\NASM`):

```powershell
[Environment]::SetEnvironmentVariable("Path", [Environment]::GetEnvironmentVariable("Path", "User") + ";$env:LOCALAPPDATA\bin\NASM", "User")
```

Then open a new terminal, so it finds them. These should all answer:

```powershell
cargo --version
cmake --version
nasm -v
```

NASM also gives OpenH264, the software video codec for Go Live and cameras, its fast assembly.

### Step 2 — Get the code and run it

```powershell
git clone https://github.com/VRonGitHub/RustCord.git
cd RustCord
cargo run --release -- --demo   # demo with simulated servers, no account needed
cargo run --release             # log in with your Discord account
```

The first build compiles about 490 crates: 7 minutes on a 6-core Intel i5-8400, and about 2 GB
in `target`. Later ones only rebuild what changed. The program ends up in
`target\release\rustcord.exe`, which you can run directly from then on.

### Step 3 — Build the installer (optional)

`build-installer.cmd` builds everything in release mode and writes
`dist\RustCordSetup-<version>.exe` with its `.sha256`:

```powershell
.\build-installer.cmd
```

<details>
<summary><b>Building on Linux</b></summary>

Install Rust with [rustup](https://rustup.rs) (distributions' own Rust packages are often older
than 1.98), Git and the development libraries:

```sh
# Ubuntu 22.04+ / Debian 12+
sudo apt install build-essential pkg-config cmake nasm clang libclang-dev libwebkit2gtk-4.1-dev libgtk-3-dev \
  libasound2-dev libdbus-1-dev libxdo-dev libpulse-dev libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev
# Fedora
sudo dnf install gcc gcc-c++ pkgconf-pkg-config cmake nasm clang-devel webkit2gtk4.1-devel gtk3-devel \
  alsa-lib-devel dbus-devel libxdo-devel pulseaudio-libs-devel gstreamer1-devel gstreamer1-plugins-base-devel
# Arch
sudo pacman -S --needed base-devel cmake nasm clang webkit2gtk-4.1 gtk3 alsa-lib dbus xdotool libpulse \
  gstreamer gst-plugins-base
```

Then build it, and pack it if you like:

```sh
cargo run --release -- --demo         # try it straight away
cargo build --release                 # the program: target/release/rustcord
sh packaging/linux/package.sh         # dist/RustCord-<version>-linux-x86_64.tar.gz
```

`.github/workflows/linux.yml` is the exact recipe GitHub uses for the releases, on Ubuntu 22.04.

</details>

<details>
<summary><b>Building on macOS</b></summary>

Install Rust with [rustup](https://rustup.rs), Git, the Xcode Command Line Tools and CMake (on
an Intel Mac optionally NASM too, for OpenH264's fast assembly):

```sh
xcode-select --install
brew install cmake
brew install nasm   # optional, Intel Macs only
```

Then build it:

```sh
cargo run --release -- --demo         # try it straight away
cargo build --release                 # the program: target/release/rustcord
```

`packaging/macos/package.sh` turns an Apple Silicon and an Intel build into
`dist/RustCord-<version>-macos-universal.dmg`; `.github/workflows/macos.yml` is the exact recipe
GitHub uses for the releases, and starts the app on a Mac to check it.

</details>

<details>
<summary><b>Good to know</b></summary>

- `cargo test --workspace` runs more than 1,400 unit tests.
- `cargo run` and `cargo build` at the root are about RustCord itself; the Windows installer is
  built only by `build-installer.cmd` (or `-p rustcord-setup`).
- A build from source has no RustCord badge registry unless you give it one: set
  `RUSTCORD_REGISTRY_URL` to its address before building (`server/README.md` explains how to run
  your own). Everything else works the same.
- Debug builds (`cargo run` without `--release`) work but are slower, and they enable the
  developer switches (`RUSTCORD_DEV_*`, `RUSTCORD_DUMP_*`); release builds compile those out
  unless you pass `--features dev-hooks`.

</details>

<a id="build-problems"></a>
<details>
<summary><b>If the build fails</b></summary>

- **"is `cmake` not installed?"**: CMake is missing, or the terminal was open before it was
  installed. Install it (step 1) and open a new terminal.
- **"linker `link.exe` not found"**: the Build Tools are missing the "Desktop development with
  C++" workload. Add it in the Visual Studio Installer (**Modify**).
- **A package "requires rustc 1.98"** (or newer): your Rust is older. Run `rustup update`.
- **btls-sys: "Unable to find libclang"** or **"No CMAKE_ASM_NASM_COMPILER could be found"**:
  LLVM or NASM is missing (step 1), or the terminal was open before they were installed. On
  Windows, NASM must be on PATH (step 1's last line); `LIBCLANG_PATH` can point at LLVM's `bin`
  folder if it lives somewhere else.
- **Windows, with a `-gnu` toolchain** (`rustup show` lists `x86_64-pc-windows-gnu`): RustCord is
  built with MSVC. `rustup default stable-msvc` switches to it.
- **Linux, "The system library `…` required by crate `…` was not found"**: one of the development
  libraries above is missing; the message names it (`webkit2gtk-4.1`, `gtk+-3.0`, `alsa`…).
- **NASM installed after a first build**: OpenH264 isn't rebuilt by itself. Run
  `cargo clean --release -p openh264-sys2` once.
- **Out of disk space**: the build fills `target` (about 2 GB for a release build; debug builds
  and tests add their own). `cargo clean` empties it.

Still stuck? [Report it](https://github.com/VRonGitHub/RustCord/issues/new?template=bug_report.yml)
(area "Building from source") with the end of the build's output.

</details>

<a id="features"></a>
## 📋 Features

<details open>
<summary><b>💬 Chat</b></summary>

- Live messages with resume and reconnect; history loads as you scroll up and keeps your place
- Sending, replies (with a ping toggle), editing (↑ edits your last message), deleting, typing indicators
- Discord markdown: bold, italics, underline, strike, spoilers, quotes, lists, headings, subtext,
  masked links, mentions, custom emoji, `<t:…>` timestamps, and code blocks highlighted in
  Discord's colours (Rust, JS/TS, Python, the C family, Lua, shell, SQL, JSON/YAML/TOML, CSS, diff,
  HTML, and `ansi` with its own colours)
- Text selected across several messages, links and mentions included, and copied in one go, with
  who wrote it and when
- Discord's format bar over selected text, also while you edit a message; long code blocks open in
  a window of their own with line numbers, wrapping and a language picker
- Images, files, embeds, stickers, forwarded messages, polls, and an audio player for attachments;
  Spotify links drawn as Spotify's player, which only loads when you press play
- Emoji (Twemoji, jumbo emoji), reactions, and emoji, GIF and sticker pickers, the emoji and sticker
  ones also with the arrow keys; `/gif` and `/sticker` search from the message box
- Uploads by button, drag and drop or paste (screenshots, copied pictures and files); pasted text
  too long for one message goes as message.txt. A picture editor crops, draws, writes and blurs
  before you send
- Text in pictures: select it in the image viewer and copy it. It is read on your PC, by Windows,
  by macOS, or by Tesseract on Linux
- A media gallery for every chat, and a chat saved to a file (HTML, Markdown or JSON)
- Emoji drawn as Discord, Apple, Google, Microsoft or Facebook draw them (Settings → Appearance)
- Discord's message menu and hover toolbar (hold Shift for its extra buttons and a Delete that
  doesn't ask), the red NEW line and the "new messages since…" bar
- Messages and profiles reported to Discord, with Discord's own form
- "New messages below" when somebody writes while you read further up, and an arrow back to the
  start of a channel or post. What you send doesn't scroll you away from what you read (Settings →
  Appearance → Chat Box changes that)
- Hebrew, Arabic and other right-to-left messages read from right to left, also while you write them
- Inbox (Ctrl + I): Unreads, Mentions, Bookmarks, Reminders and Scheduled messages
- Videos play in the chat; Discord's media viewer, text-file previews and sensitive-media filters
- Search with Discord's Filters window, sort, history and DM search, kept for each server and DM
  while you look elsewhere, and in a single thread or post; keyboard navigation of messages (Tab in
  the message box) and Discord's shortcuts (Ctrl + / lists them)
- Forum channels, with how many of their posts are new, threads and the Threads list. A forum's
  open posts fold away under it
- Slash commands as in Discord: each app's commands as you type `/`, options as pills with member,
  role and channel pickers, a bot's own suggestions, and Discord's checks before sending

</details>

<details>
<summary><b>🏠 Servers, DMs and friends</b></summary>

- Servers with folders, categories and per-channel permission checks, so hidden channels stay hidden
- Favorites, Stage channels, Discover, Events, Server and Channel Settings (with Discord's Server
  Profile page: traits, games and the server's card as it will look), Mod View, onboarding,
  membership applications, and apps: the App Directory and apps' commands in message and user menus
- Several accounts: Switch Accounts in the account menu
- DMs and group DMs, unread state and mention badges synced with Discord
- Friends page (online, all, pending, blocked), with sorting, filters and labels of your own; quick
  switcher, invites, muting and notification levels
- A command palette (Ctrl + Shift + P, or `>` in the quick switcher): settings, status, plugins,
  themes and more by name
- Customise Look, in a person's menu: a name, colour and picture of your own for them. Icons of
  your own for server folders. Both stay on your PC
- Notification sounds of your own for a server, a channel or a person, Quiet Mode and quiet hours
- discord:// links and invites open in RustCord (Settings → System)
- Remembers where you were in every server and chat, also after a restart
- Desktop notifications (on Windows you can answer, react or mark as read right in them), and a
  tray icon: closing the window leaves RustCord running there, as in Discord (System → General →
  Minimize RustCord to System Tray)
- Opens on the monitor, at the place and size it was closed at (Windows)

</details>

<details>
<summary><b>🎙️ Voice and video</b></summary>

- Voice channels and calls: mute, deafen, devices, volumes, Voice Isolation (noise suppression),
  echo cancellation (WebRTC's AEC3), ping stats and automatic rejoin
- Pop a server call out into a window of its own, as in Discord's desktop app: streams keep
  playing there while the main window is minimized or in the tray
- Calls start in the voice region closest to you: RustCord measures the regions as Discord's
  desktop app does (Discord in a browser can't), and streams follow the channel's Region Override.
  Voice playback adapts its delay to a jittery connection and rebuilds lost packets from the
  next one when the sender includes a copy (Opus FEC)
- Per-person volume (0–200 %) and local mute, plus server mute, deafen and disconnect with permissions
- Emoji reactions in calls, Ring and Stop Ringing for single people, and a question before you
  switch calls (which can be turned off)
- An audio mixer, Microphone Boost, a ring of your own around whoever talks, and a sound of your
  own when you join. Graphs of ping, jitter and packet loss, and a comparison of the voice regions
- Who is in your call, with their pictures, who talks and who is muted, at the bottom left while
  you look at another chat (Voice & Video → Show who is in your call)
- A ringtone of your own, also for a single person
- A DM call you're alone in ends after five minutes
- Camera video in calls
- Go Live: share a screen or window at 720p, 1080p, 1440p or source quality, at 15, 30 or 60 fps
  as far as your Nitro or the server's boosts allow, with audio
  (Windows 10 version 2004 or newer, Linux with PulseAudio or PipeWire, or macOS 13 or newer); watch
  other people's streams, up to four at once, each playing in its tile, or one on the stage with the
  call below it. The mouse wheel zooms into a stream, and Stop Watching leaves it, not the call
- Capture cards and cameras as a stream, with their own sound (Go Live → Devices; Windows and
  Linux), quality presets, and a card with a stream's statistics
- Games in exclusive fullscreen stay live in your stream on Windows: where Windows 11 can't capture
  such a game (Minecraft Java on an NVIDIA GPU with two screens, for one) and the stream freezes,
  RustCord makes the game's window one pixel taller while you stream it (Voice & Video → Fix Frozen
  Fullscreen Games)
- Soundboard: every server's sounds and Discord's, and you hear the ones others play
- Push to Talk and Push to Mute (with Discord's sounds), and Toggle Mute / Toggle
  Deafen / Toggle Screen Share / Toggle Streamer Mode keybinds that work in any app, also on
  Mouse 4, Mouse 5 or the middle button, and with two keys together. Push to Talk can keep the
  microphone open for a moment after you let go (new on Linux and macOS, see "Good to
  know" under [Downloads](#downloads))
- A game overlay like Discord's desktop app's: voice, chat, notifications and quick actions over
  your game, in see-through windows of RustCord's own, nothing added to the game (Windows; new on
  Linux and macOS). In its chat you answer, react and mention people without leaving the game
- End-to-end encrypted calls (Discord's DAVE protocol). RustCord asks before it shows a stream that isn't

</details>

<details>
<summary><b>👤 Profiles and presence</b></summary>

- Profile cards and full profiles: banners, badges, pronouns, bios, roles, mutual friends and servers, connections
- Names in role colours (gradient and holographic ones too), role icons, server tags, avatar
  decorations, nameplates
- Statuses, custom statuses and activities; set your own from the account menu
- Rich Presence: games that support Discord's RPC show up as your activity. Game invites join a
  friend's game, and friends can join yours, where the game supports it
- Registered Games: with Detect Running Games on, RustCord notes when and how long you played, on
  your PC, and shows it under Recent Activity on your own profile. Others see your games there only
  if you also turn on Add my games to Recent Activity, which tells Discord (both off by default)
- Spotify: see what friends are playing, a Spotify controller and Listen Along
- SoundCloud: the song a SoundCloud tab plays shows as your activity, with its cover and a
  Listen on SoundCloud button, like Spotify's (Windows, Linux and macOS; Settings → Activity
  Privacy)
- Streamer Mode as in Discord: names cut to their first letter, personal information hidden,
  and on by itself while OBS, XSplit and the like run
- Quests, from accepting one to its reward: videos (on Windows and Linux), codes, Orbs and
  decorations. Quests to play or stream a game only count in Discord's desktop app
- Profile editor for your main and server profiles (Settings → Profiles), with a library: 72 colour
  gradients, themes made from your pictures, bio templates, and whole profiles kept on your PC to
  switch between
- Settings → Account → Account Standing; Settings → Nitro

</details>

<details>
<summary><b>🎨 Look and feel</b></summary>

- Discord's Light, Ash, Dark and Onyx themes, your account's Nitro client theme, every Nitro
  gradient preset, and RGB, whose colours go round the hue wheel
- UI Themes (Settings → Appearance): Classic, Discord's look; macOS, with a see-through window
  (Windows 11), a Dock-like server list and rounder controls; or Horizontal, with the server list
  along the top, so the channels and chat get the full width
- Your own look (Settings → Appearance): a theme of up to five colours that can move, an accent
  colour, a background picture with blur and brightness, single colours, any installed font, and
  how round corners are. Copy Look and Paste Look share it as text
- Pages, lists, folders and menus glide instead of jumping (Settings → Accessibility →
  Reduced Motion turns that off)
- What people wear (Settings → Appearance): banners, avatar decorations, nameplates, profile effects
  and profile frames, each with a switch. What is off isn't loaded
- App Icon (Settings → Appearance): five icons, or one in your own colours or from your own
  picture, for the window, the tray, the taskbar or Dock, RustCord's shortcuts and the Home button
- Window Layouts (Settings → System): the window's place, size, zoom and lists under a name, to
  switch between
- Discord's font (gg sans, downloaded from Discord at the first start), icons and layout sizes, including a resizable sidebar
- RustCord's menus and settings in all 32 of Discord's languages, following your account's
  language (Settings → Language & Time)
- Vencord and BetterDiscord themes, a themes folder and wallpapers through [Rencord](#rencord)
- Game Mode (Settings → System): while a game is open, RustCord shows a blank window or one chat
  as plain text, and calls, sounds and notifications keep working (off until you pick one, for
  every game or for single ones)
- Save memory in the tray (Settings → System): 15 seconds after RustCord is minimized or hidden,
  it lets go of the pictures and videos it holds (off by default)
- High Performance Mode (Settings → Process Viewer) turns animations off, for slower PCs (GIFs and
  stickers move only while you point at them); Battery Saver does so while a laptop runs on its
  battery. The Process Viewer shows what RustCord uses of the memory, the processor and the
  graphics card, and can keep that in the title bar
- RAM Leaderboard (Settings → RAM Leaderboard): who runs RustCord with the least memory, everybody
  with their record, the first three in gold, silver and bronze, from 10 MB on or with any number.
  You're only on it if you join
- Settings backed up to a file, without logins or keys, and restored from it (Settings → System)
- Safe Mode: hold Shift while RustCord starts (or start it with `--safe-mode`) to leave out
  plugins, themes and see-through windows once, when something isn't working

</details>

Not yet: Activities (Discord's apps played together in a call).

<a id="rencord"></a>
## 🧩 Rencord

Rencord is RustCord's own client-mod system, inspired by Vencord. Vencord plugins patch Discord's
web code, which RustCord doesn't have, so they can't run as they are. Rencord gives plugins
native hooks at the same points instead, and popular plugins are ported to them by hand.

| Plugin | Vencord equivalent | What it does |
| --- | --- | --- |
| MessageFilter | (none) | Hides or folds chat messages by phrase, regular expression or user ID, optionally in one server or channel. Local only. |
| MessageLogger | MessageLogger | Keeps deleted messages (red text or overlay) and shows edit history. Ignore lists for users, channels and servers. A searchable log stays in memory unless you opt into local storage. |
| ClearURLs | ClearURLs | Strips tracking parameters (`utm_*`, `fbclid`, `si`, Amazon `/ref=`, …) from links before they're sent. Custom rules supported. |
| MessageSelect | (none) | Hold Ctrl + Shift and click messages to check them off. Ctrl + C then copies them all, and a right click on one of them deletes them all, one after the other with a pause between (8 seconds, or longer); Esc clears. |
| SilentTyping | SilentTyping | Others don't see "is typing…" from you. |
| NoReplyMention | NoReplyMention | Replies start with "@" off, so they don't ping the author unless you turn it on. Ignore list for channels. |
| TextReplace | TextReplace | Your own `find => replace` rules, run on your messages before they're sent (and edits, if you like). |
| SendTimestamps | SendTimestamps | Write `HH:MM` in a message and it becomes a live Discord timestamp for today, or tomorrow if the time has passed. |
| VoiceMessages | VoiceMessages | Hold the microphone button in the message box to record a voice message, let go to send it; drag away or press Escape to cancel. |
| SpotifyControls | SpotifyControls | A Spotify player above the account panel: play and pause, next and previous, shuffle, repeat, the seek bar, volume and your playlists. Needs Spotify Premium, connected to your Discord account. |
| VoiceEffects | (none) | Microphone equaliser, pitch, echo, robot and radio effects. Try them with Mic Test. |
| VolumeBooster | VolumeBooster | Raises the local volume limit for people and streams to 300%, 400% or 500%, with clipping protection. |
| MicSoundboard | (none) | Where Discord's soundboard can't be used, sounds play through your mic. Also plays another application's live audio through your mic (Windows and Linux), with its own volume. |
| MemberCount | MemberCount | How many people a server has, and how many are online, in its server-list tooltip and at the top of the member list. |
| PlatformIndicators | PlatformIndicators | Which devices people are on (desktop, mobile, web or console), beside their names in the member list, DMs and chat, or lined up at the lists' right end. |
| AnonymiseFileNames | AnonymiseFileNames | Files you upload get a new name (random letters, one you choose, or the time), keeping the extension and spoiler mark. A button on each attachment renames it or keeps its name. |
| Unindent | Unindent | Code blocks you send or edit lose the indentation every line shares. |
| ReverseImageSearch | ReverseImageSearch | "Reverse Image Search" in a picture's message menu opens it in Google Lens, Yandex, TinEye, Bing, SauceNAO or IQDB. |
| FakeMessage | FakeMessage | Fake messages, call logs and incoming-call screens drawn only on this PC: ghost/phone/incoming buttons in the message box, `/fakemessage` and `/fakecall`, and a right-click Fake Message on people. Nothing is sent to Discord. |
| Translate | Translate | "Translate" on a message's hover bar or menu shows its text in your language, in place of the original and marked as translated, or under it (a setting). It is translated on your PC with Firefox's offline models: no message goes to a translation service. Each language is downloaded once (about 25 MB). A setting picks MyMemory and Google Translate instead, which know more slang; the texts you translate are then sent to them. |
| SilentMessageToggle | SilentMessageToggle | A bell in the message box sends your messages silently, like `@silent`. |
| ReadAllNotificationsButton | ReadAllNotificationsButton | "Read All" under Home marks every server as read. |
| ShowMeYourName | ShowMeYourName | Usernames beside (or instead of) nicknames in chat. |
| TypingIndicator | TypingIndicator | Dots after a channel's name while someone types in it; who, in the tooltip. |
| TypingTweaks | TypingTweaks | Avatars and role colours in the “… is typing…” line above the message box, and who is typing when several people are. |
| CallTimer | CallTimer | "Connected for 1:02:03" in the Voice Connected panel. |
| Dock | (none) | The server list magnifies under the pointer like macOS's Dock, in any UI theme (the macOS UI theme has it on already). |
| AlwaysTrust | AlwaysTrust | Links to other sites open without the "Leaving RustCord" prompt. Off unless you switch it on. |
| NoBlockedMessages | NoBlockedMessages | Messages from people you've blocked (and, if you like, ignored) aren't shown, and don't count as missed. |
| BetterNsfwTag | (none) | An NSFW badge after the name of age-restricted channels. |
| GameActivityToggle | GameActivityToggle | A button beside Mute and Deafen that turns "Share my activity" on and off. |
| BetterFolders | BetterFolders | An open folder's servers get a column of their own beside the server list, plus rules for when folders open and close. |
| PinDMs | PinDMs | Direct messages sorted into groups of your own, with names and colours, above the rest of the list. |
| NoPendingCount | NoPendingCount | No count badges for incoming friend requests and message requests (each can be kept). |
| BetterGifPicker | BetterGifPicker | Opens the GIF picker on your favourites, with folders and searchable tags kept on this PC. |
| ShowHiddenChannels | ShowHiddenChannels | Channels you can't see stay in the channel list with a lock; opening one shows a lock screen. Only what Discord already sent is used, nothing is fetched. |
| FakeNitro | FakeNitro | Server emoji and stickers you can't use go out as links to their pictures (animated stickers as a GIF made on your PC; Lottie ones can't be faked), and such links are drawn as the real thing. Every Go Live resolution and frame rate can be picked; Discord still sets the bitrate. Others see links. |
| FakeProfileThemes | FakeProfileThemes | A profile theme without Nitro: the two colors hide in your bio, and people with this plugin (in RustCord or Vencord) see them. |
| CompressToFit | (none) | A file over your upload limit (10 MB without Nitro, more with Nitro or in a boosted server) is compressed on your PC to fit before it is sent, with a Cancel button: still pictures become JPEGs (transparent parts turn white) and, on Windows, videos become MP4s through Windows' own codecs. The file on disk stays as it is. |
| OpenInApp | OpenInApp | Spotify, Steam and TIDAL links open in their apps when those are installed, each with its own switch. A middle click still opens the browser. |
| StaffTag | (none) | Marks the people who run a server: a crown beside its owner, a shield beside administrators and moderators, and a thread beside whoever started the one you're in. Never beside bots. |
| RepeatCounter | (none) | Shows how many times somebody has said the same thing, such as ×3 beside their third message with the same words. |
| ServerDetails | (none) | A server's owner, age, when you joined, its channels, roles, boosts and language in its server-list tooltip. Only what Discord already sent is used. |
| ViewProfilePicture | (none) | Buttons in a profile's banner open the avatar and the banner at full size. |
| USRBG | USRBG | Custom profile banners from the USRBG database for anyone, without Nitro, on profiles and in voice calls (off by default; asks usrbg.is-hardly.online for its public banner list while enabled). |
| CharacterCounter | CharacterCounter | Your message's length and Discord's limit (2,000, or 4,000 with Nitro) above the message box, coloured as you get close. |
| CopyFileContents | CopyFileContents | A button on text file previews copies the file's contents (the first 50 KB of a bigger one). |
| NewGuildSettings | NewGuildSettings | Applies selected server notification and channel settings once after a successful join in RustCord. |
| UserHistory | (none) | Earlier names and cached avatars of friends and DM contacts. Local, opt-in and clearable. |
| FriendsSince | FriendsSince | When you became friends, in a friend's small profile and beside their DM too. |
| ImageZoom | ImageZoom | Hold the left mouse button in the image viewer for a magnifier. Scroll to zoom, Shift + scroll to resize. |
| ImageFilename | ImageFilename | A picture's file name (or its whole address) when you hover over it. |
| RelationshipNotifier | RelationshipNotifier | A notice when a friend, a friend request, a group or a server is gone, also for what went while RustCord was closed. The list it compares with stays on your PC, beside RustCord's other cached account data. |
| ReplyTimestamp | ReplyTimestamp | When the message someone replied to was sent, in the line above the reply. |
| ServerListIndicators | ServerListIndicators | How many friends are online, or how many servers you're in, under Home. |
| ShowTimeoutDuration | ShowTimeoutDuration | A clock beside the name of someone in a timeout, with how long it still lasts. |
| VoiceChatDoubleClick | VoiceChatDoubleClick | Voice channels in the channel list are joined with a double click, so a stray click doesn't connect you. |
| CopyUserURLs | CopyUserURLs | Copy a user profile link from their context menu. |
| CopyEmojiMarkdown | CopyEmojiMarkdown | Copy the markup of custom emoji from the emoji picker. |
| VoiceDownload | VoiceDownload | Open the audio file of a voice message in your browser. |
| AlwaysExpandRoles | AlwaysExpandRoles | Show all roles in profile popouts without expanding the list. |
| ForceOwnerCrown | ForceOwnerCrown | Show the actual server owner crown in chat, member lists and profiles, independently of StaffTag. |
| BetterRoleDot | BetterRoleDot | Copy role colours and optionally show both dots and coloured names. |
| PlainFolderIcon | PlainFolderIcon | Use a plain folder icon instead of miniature server icons. |
| NoServerEmojis | NoServerEmojis | Choose which server emoji appear in autocomplete. |
| QuickMention | QuickMention | Insert a mention of the message author into the composer. |
| NoTypingAnimation | NoTypingAnimation | Keep typing indicator dots still without disabling typing indicators. |
| ImageLink | ImageLink | Keep standalone image and GIF links visible above their previews. |
| NoMosaic | NoMosaic | Show multiple image and video attachments separately instead of as a mosaic. |
| ShowAllMessageButtons | ShowAllMessageButtons | Expand the message hover toolbar without holding Shift, keeping the More menu. |
| ViewRaw | ViewRaw | Copy locally cached message, channel and server JSON from context menus. |
| PreviewMessage | PreviewMessage | An eye in the message box shows your message as it will look, only to you, before you send it. |
| MessageLatency | MessageLatency | Show estimated send delays when messages have a usable timestamp nonce. |
| IrcColors | IrcColors | Gives everyone's name in chat a colour of its own, always the same one, as IRC clients do. |
| RoleColorEverywhere | RoleColorEverywhere | Role colours for mentions in chat and for the people in voice channels too. |
| MessageClickActions | MessageClickActions | Double-click a message to edit it or reply to it; hold Backspace and click to delete it. |
| QuickReply | QuickReply | Ctrl + ↑ in the message box replies to the newest message, and to the one above it with each press; Ctrl + ↓ goes back. |
| RevealAllSpoilers | RevealAllSpoilers | Ctrl + click a spoiler to reveal every one in the message, Ctrl + Shift + click for the whole chat. |
| GifPaste | GifPaste | A GIF you pick goes into the message box as a link instead of being sent at once. |
| FavoriteEmojiFirst | FavoriteEmojiFirst | Your favourite emoji come first when you type `:`. |
| BlurNSFW | BlurNSFW | Pictures in age-restricted channels are blurred until you point at them. |
| UserVoiceShow | UserVoiceShow | A speaker beside the names of people who are in a voice channel; which one, in the tooltip. |
| VcNarrator | VcNarrator | Says aloud who joins and leaves the voice channel you're in, with your system's own voice. |
| CustomIdle | CustomIdle | How long it takes until your status turns to Idle by itself, or never. |
| SortFriendRequests | SortFriendRequests | Friend requests are sorted by when they came, the newest first. |
| CopyMessageTimestamp | (none) | Copy a message timestamp as Discord full-date markup. |
| CopyMessageQuote | (none) | Copy message text as a Markdown blockquote without sending anything. |
| CopyAttachmentLinks | (none) | Copy non-spoiler HTTPS attachment links from a message. |
| AutoDNDWhilePlaying | AutoDNDWhilePlaying | Changes your status while a game is running and puts yours back afterwards. Needs Detect Running Games. |
| OnePingPerDM | OnePingPerDM | Play only one notification sound per unread DM or group DM, with optional mention exceptions. |
| StreamerModeOnStream | StreamerModeOnStream | Automatically enable Streamer Mode while sharing your own screen in a Discord call. |
| HideChatsOnStream | (none) | Covers your chats (all of them, or only direct messages) while you share your screen or Streamer Mode is on, until you click Show. Their notifications don't say what was written. |
| AutoClaimGifts | (none) | Claims every gift in the chat you have open. Discord doesn't allow automating an account, so using it is at your own risk. |
| QuestHelper | (none) | "Watch All" on the Quests page plays all your video quests one after the other, and finished quests are claimed by themselves. It fakes nothing: videos count while they really play in front of you. Discord doesn't allow automating an account, so using it is at your own risk. |
| DoNotTrack | (none) | One switch for no activity at all: no game detection, no local Rich Presence connections, nothing shared about what you play or listen to, and no RustCord badge. |
| BetterSessions | BetterSessions | Enhances the sessions (devices) menu: exact last-used timestamps, custom names saved on your PC, NEW badges for sessions first seen, and optional background checks with a desktop notification for new sessions. |
| CustomRPC | CustomRPC | Named Rich Presence profiles you write yourself: type, application name and ID, lines and links, images, buttons, party size and timestamps, in a grouped settings form. |
| McpServer | (none) | Lets AI apps on your PC, such as Claude and Codex, use RustCord for you through the Model Context Protocol: read and write messages, set up servers, join calls, and use the window. Each AI app has to be let in by you, and RustCord asks before one changes anything (or only lets it look, or doesn't ask at all). [How to connect one](docs/ai-apps.md). Discord doesn't allow automating an account, so using it is at your own risk. |
| MusicRichPresence | MusicRichPresence | Shows what you are listening to from Last.fm, ListenBrainz or a self-hosted ListenBrainz-compatible server as your Discord status (Playing or Listening to), with cover art, links and an optional profile button. |
| HideMedia | HideMedia | Hide attachments, embeds, stickers and components for individual messages via a hover button or context menu, remembering hidden messages across restarts. |

Plugins are switched on and configured in **⚙ → Rencord Plugins**. It shows the plugins that are on
and a box for each kind (Messages, Appearance, Servers & Channels, Friends & Profiles, Voice &
Video, Media, Privacy & Safety, Utility, and Your Plugins). A box opens its plugins as cards, and a
card opens the plugin's settings in a window of their own. The search box looks through every plugin
and its settings at once. MessageLogger and ClearURLs start on; the rest start off. A plugin that
crashes is turned off instead of taking RustCord down.

**Coming from Vencord?** **Import from Vencord…** on that page switches on the plugins you use in
Vencord, or in a client built on it such as Vesktop, with the same settings. RustCord finds them on
your PC; from a browser, take the file that Vencord's **Backup & Restore** exports. It only switches
plugins on, and leaves Vencord as it is.

**Plugin Profiles…** keeps sets of plugins with their settings to switch between, and
**Resource Use…** shows how much time each plugin's code has taken.

**Your own plugins:** RustCord also runs small WebAssembly plugins, which can change a message's
text before it is sent. Only enable code you trust.
[How to write and install one](docs/wasm-plugins.md).

**Themes:** ⚙ → **Themes** takes a Vencord/BetterDiscord theme URL or a local `.css` file, plus
QuickCSS, and lists the `.css` files in RustCord's themes folder (Open Themes Folder, Add a Theme
File…, or drop one onto the page), one switched on at a time. Rencord follows a theme's `@import`s
(https only), resolves its CSS variables (ClearVision's and CSS's relative colours too) and maps
its colours onto RustCord. A wallpaper the theme names (`--background-image`, https only) shows
behind see-through panels, with a Transparency slider. A theme made for a see-through window
(Discord Mica and others that clear the page's background) gets one with Windows 11's Mica behind
its panels; elsewhere its see-through colours lie over the base theme's. The font a theme names
(`font-family` on `*`, `body` or `:root`, or `--font-primary` / `--font-code`) is used when it's
installed on the PC; on Linux `system-ui` is the font picked in your desktop's settings, which
**Settings → Appearance → Use System Font** uses without a theme. Layout rules don't carry over.

<details>
<summary><b>Writing a plugin</b></summary>

Implement `rencord::Plugin` in `crates/rencord/src/plugins/` and register it in
`plugins::builtin()`. Every hook has a no-op default:

```rust
pub struct NoReplyMention;

impl Plugin for NoReplyMention {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "NoReplyMention",
            name: "NoReplyMention",
            description: "Don't ping people when replying.",
            authors: &["you"],
            vencord_equivalent: Some("NoReplyMention"),
            default_enabled: false,
        }
    }

    fn before_send(&mut self, _cx: &Cx, msg: &mut OutgoingMessage) -> bool {
        if msg.message_reference.is_some() {
            msg.allowed_mentions = Some(AllowedMentions {
                parse: vec!["users".into(), "roles".into(), "everyone".into()],
                replied_user: false,
            });
        }
        true // return false to cancel sending
    }
}
```

Hooks: `before_send`, `before_edit`, `message_create`, `message_update`, `message_delete`,
`typing`, `reply_mention`, `message_actions` / `run_message_action` (the context menu, and the
hover bar with `hover_bar`), `start` and `stop`. Settings are declared with
`SettingDef::{bool, text, number, select}` and RustCord draws their UI.

</details>

<a id="privacy"></a>
## 🔒 Privacy and security

- **Logging in** happens on Discord's own login page (password, 2FA, captcha, QR code, passkey),
  shown in an embedded browser (WebView2 on Windows, WebKitGTK on Linux, WebKit on macOS) and
  closed as soon as you're in. What the page asks of Discord's API, RustCord sends for it on
  its own connection, so the session token goes straight to RustCord and never to the page.
  RustCord keeps it in Windows Credential Manager, your Linux desktop's keyring or the macOS
  Keychain, and only ever sends it to discord.com.
- **No telemetry:** RustCord sends none and doesn't call Discord's tracking endpoints. The one
  number it can send, your lowest average memory use for the RAM leaderboard, only goes out if you
  join that.
- **Blending in:** it presents itself to Discord as Discord's own web client, opens its
  connections as a current browser does, and paces its requests like it, because clients that
  stand out risk being flagged by Discord's anti-spam.
  That includes your PC's language and time zone, which Discord's login page sends anyway: a
  login that changes them a second after sign-in is one Discord ends.
- **Local data:** so your account opens instantly, a snapshot of it (servers, channels, DMs,
  friends, read states; never the token) and the newest messages of recently opened channels
  are kept in `%LOCALAPPDATA%\RustCord`, encrypted for your Windows account, and deleted when
  you log out. On Linux they're in `~/.cache/rustcord`, on macOS in
  `~/Library/Caches/dev.RustCord.RustCord`, in a folder only your user can open, but not
  encrypted there yet. The two cookies Discord knows your device by are kept in the same place,
  as a browser would, until you reset or uninstall RustCord.

<details>
<summary><b>Everything RustCord connects to</b></summary>

- discord.com and Discord's CDN. The API, gateway and image downloads use proxy
  environment variables and can use a manual proxy set in Windows or macOS.
  With no proxy set they connect directly. Automatic proxy scripts and discovery
  aren't supported by these connections. Windows bypass rules have limited
  support (no `<local>`), and the API and gateway ignore the macOS bypass list.
  The login browser uses its own system settings, so its route may differ.
  Voice sockets and UDP traffic connect directly. As in a browser, a certificate authority that
  your system trusts is trusted here too: an antivirus or a company's proxy that looks into
  encrypted traffic adds one
- Discord's voice latency test, as Discord's desktop app runs it: 1–31 s after RustCord connects
  and every 6 hours, it asks latency.discord.media for the nearest voice regions and pings the
  test servers listed there (a few dozen small UDP packets), so calls start in the region that
  answers fastest. No token or account data goes with it
- jsDelivr, for the emoji images: Discord's own (Twemoji), or those of the Emoji Style you pick in
  Settings → Appearance (it sees your IP address and which emoji are drawn). When it can't be
  reached, they come from fastly.jsdelivr.net, unpkg.com or raw.githubusercontent.com, which then
  see the same
- Discord's list of harmful sites, a file on its CDN, when the "Leaving RustCord" window opens
  and at most once a day. The link is looked up in it on your PC
- the hosts of images, link previews and media players in messages (YouTube, Spotify, Twitch,
  Tenor and so on), as Discord's own client does, and hCaptcha or Cloudflare Turnstile
  (challenges.cloudflare.com) when Discord asks for a captcha
- any theme URL you enter, and the stylesheets (`@import`) and wallpaper a theme names (https only)
- Spotify's Web API, for the Spotify controller and Listen Along, with the Spotify token
  Discord keeps for your connected account
- SoundCloud (soundcloud.com and api-v2.soundcloud.com), for the SoundCloud status (on by
  default; Settings → Activity Privacy), **only while** a SoundCloud tab plays: RustCord reads
  the public client ID from SoundCloud's home page, then searches for that tab's song (its
  title and artist) to find its page and cover. A song is searched for only when its tab's
  title or address shows it's SoundCloud's, so songs from other sites are never sent. No
  account data goes with it
- Last.fm or ListenBrainz, **only if you turn on** the MusicRichPresence plugin and enter a
  username: Last.fm needs your own API key, and RustCord then asks ws.audioscrobbler.com what
  is playing now. ListenBrainz asks api.listenbrainz.org, or the API and instance URLs you set
  for a self-hosted server, and may ask coverartarchive.org and musicbrainz.org for cover art
  and links. The service sees your IP address and username, and the plugin's Last.fm API key
  stays on your PC and is never written to the logs
- AI apps, **only if you turn on** the McpServer plugin and let one in: RustCord sends nothing over
  the network for it. The AI app runs on your PC and gets what it asks RustCord for, such as the
  messages of a channel, and may send that on to the company behind it. RustCord asks you before one
  reads a direct message ([what they can see and do](docs/ai-apps.md#what-they-may-do))
- the RustCord registry, **only if you turn on** Settings → Data & Privacy → **Show that I use
  RustCord** (off by default). RustCord then says hello every few minutes with a SHA-256 of
  your user ID, which is what the RustCord badge is made from, and asks about the profiles you
  open in the same form. The registry stores no IDs, but anyone who already knows an ID can ask
  whether that person uses RustCord and when they were last seen.
- rustcord.app, for the RAM leaderboard (Settings → RAM Leaderboard), **only when you open that
  page**, which reads the list, and **only if you join it** beyond that. Joining authorises
  RustCord's Discord application (scope `identify`, nothing more), so your name and picture come
  from Discord. RustCord then sends your record, the lowest its average memory use has been (from
  10 MB on, and below that if there was one), every six hours, or ten minutes after the last
  time if it's a new one, with a random secret and nothing else. The site keeps your user ID, name,
  picture's hash, system and records with when they came, and shows them to everybody, and when it
  last heard from your RustCord, which it doesn't show. **Leave** deletes them at once. What comes
  back is checked in RustCord before it's shown: names are plain text, pictures only load from
  Discord's own server, and nothing in it is a link ([how that works](apps/rustcord/src/ram_board.rs)).
- GitHub (api.github.com and its release downloads), for automatic updates: an installed
  RustCord (from the Windows installer, Linux's `install.sh`, or in Applications on a Mac) asks
  for the latest release (with Get beta updates on, the list of releases, betas included) a
  minute after it starts, every 6 hours, and when rustcord.app names a new version, unless you
  turn off both Update automatically and Announce new versions in Settings → About. A copy that
  wasn't installed asks only once Check for new versions is switched on there (off by default).
  Go Back… (Settings → About) puts the release before yours back the same way. It sends nothing
  about you or your account.
- rustcord.app, under the same settings: every 5 minutes RustCord reads the newest version number
  from a small file there, so that updates arrive within minutes. It sends nothing about you or
  your account; Cloudflare, which hosts the site, sees your IP address, as any web host does.
  The file can also hold a short message from the RustCord team, such as news of an outage, shown
  in a bar at the top (**Show RustCord team messages** in Settings → About turns that off).
  It is plain text without links; at most it has a button to a Discord server, which asks before
  you join, or it is a question whether you want to join one, which comes up once. The team can
  leave out the people who are in that server already or have said no before; RustCord knows that
  by itself.
  It shows a message only with the signature of a key that isn't on GitHub or the website ([how
  that works](apps/rustcord/src/team_message.rs)).
- Mozilla's download server (firefox-settings-attachments.cdn.mozilla.net), **only if you turn on**
  the Translate plugin, the first time you translate from or into a language: it downloads that
  language's Firefox Translations model (and, once, Firefox's 0.9 MB language identification
  model), which RustCord checks against the SHA-256 built into it.
  The server sees your IP address and which language; messages are translated on your PC and never
  sent, unless you pick MyMemory and Google Translate in the plugin's settings, which then get the
  texts you translate (api.mymemory.translated.net and translate.googleapis.com).
- USRBG (usrbg.is-hardly.online), **only while** the USRBG plugin is on: RustCord downloads
  the public list of USRBG user banners when the plugin starts (and again if it is switched off
  and on), then loads the banners it shows from the same host. The requests carry no Discord
  token or account data, but the host sees your IP address and which banners are drawn.

</details>

<details>
<summary><b>💾 What the installer does</b></summary>

It installs for your Windows account only, without administrator rights, into
`%LOCALAPPDATA%\Programs\RustCord`, with a Start menu shortcut, an optional desktop shortcut and
an entry in **Settings → Apps → Installed apps**. A newer installer updates RustCord in place
and keeps your settings and login; it warns before replacing a newer version with an older one.

Its first page shows where it installs (**Change** picks another folder, with the space it needs
and what is free) and has switches for the desktop shortcut and **Automatic updates** (on by
default; also under **Settings → About**). An installed RustCord then finds a new release within
minutes, downloads its installer, checks it against the published SHA-256 and installs it silently
for the next start; a blue bar across the top, or the green **Update Ready!** button in the title
bar, restarts into it.

Uninstalling removes the program, its shortcuts and its Installed apps entry. Your settings and
login stay unless you tick **Also delete my settings, cache and saved login**.

For scripts, these install and uninstall silently:

```powershell
RustCordSetup.exe /S [--dir <folder>] [--no-desktop] [--no-launch] [--auto-update | --no-auto-update]
rustcord-uninstall.exe /S [--delete-data]
```

</details>

<a id="architecture"></a>
## 🏗️ Architecture

| Folder | What's in it |
| --- | --- |
| `apps/rustcord` | The desktop app: UI (egui), account store, background network thread, demo mode |
| `apps/setup` | The Windows installer and uninstaller |
| `packaging/linux`, `packaging/flatpak` | The Linux package (desktop entry, install script, packing script) and the Flatpak manifest |
| `packaging/macos` | The macOS app bundle and .dmg, and the smoke test GitHub runs on it |
| `packaging/winget`, `bucket` | The winget manifests and the Scoop bucket, which `package-managers.yml` brings up to date for every release |
| `crates/discord` | Discord's data models, REST client with rate-limit pacing, gateway |
| `crates/voice` | Voice calls, camera and Go Live, with end-to-end encryption |
| `crates/rencord` | Plugin API, built-in plugins and the theme translator |
| `crates/nowplaying`, `crates/nowplaying-mac-helper` | What plays in other apps, for the SoundCloud status; the helper is what reads it on macOS |
| `crates/egui-d3d11` | Draws the windows with Direct3D 11 on Windows (Linux and macOS draw them with OpenGL) |
| `crates/vendor` | egui with its window loop, renderer and text engine, patched so text looks as it does in Chrome and a frame that changes nothing isn't drawn, cpal (microphone and speakers) with fixes for virtual microphones and unplugged devices, and PulseAudio on Linux, wreq (the connection to Discord) with what Chrome's newest handshake needs, and arboard (the clipboard) with a fix for pasting into Wayland programs |
| `server` | The optional registry behind the RustCord badge (a Cloudflare Worker) |
| `website` | [rustcord.app](https://rustcord.app), which deploys itself with every release |

<a id="faq"></a>
## ❓ FAQ

<details>
<summary><b>Can I get banned for using RustCord?</b></summary>

Any third-party client is against Discord's Terms of Service, so it's possible. RustCord does
what it can to look like Discord's own web client: the same identity, the same request pacing
and no automation (three plugins, AutoClaimGifts, QuestHelper and McpServer, do some; they are off
until you turn them on). It can't make guarantees, though, and Discord has suspended accounts that were
used with it. If losing an account would hurt, don't use it with RustCord.

</details>

<a id="suspended"></a>
<details>
<summary><b>Discord signed me out everywhere or disabled my account. What now?</b></summary>

This has happened right after logging in, sending a friend request, blocking someone or joining
a server, in some reports just after Discord had asked for a captcha.

1. Look for an email from Discord, in the spam folder too.
2. Set a new password with the button in that email.
3. Log in to Discord's own app or [discord.com](https://discord.com/login) first, and don't keep
   trying in RustCord: repeated logins make it worse. If the account is suspended for a time,
   stay out of RustCord until that is over.
4. To help find the cause, [open an issue](https://github.com/VRonGitHub/RustCord/issues) with
   your version, your system, what you did just before, and the log files: `rustcord.log` is this
   run's, and `rustcord-previous.log` and the ones with a number are from the five before it. On
   Windows they're in `%APPDATA%\RustCord\RustCord\config`, on Linux in `~/.config/rustcord` and on
   macOS in `~/Library/Application Support/dev.RustCord.RustCord`. They never contain your token,
   but can name servers, channels and people.

That usually ends it. If it doesn't, only [Discord's support](https://dis.gd/contact) can help.
RustCord can't see or change what Discord decides about an account. For friend requests and
joining servers, Discord's own app is the safer place.

</details>

<details>
<summary><b>Is my token safe?</b></summary>

You log in on Discord's own page. RustCord stores the token in Windows Credential Manager (on
Linux, your desktop's keyring; on macOS, the Keychain), sends
it only to discord.com, never writes it to its logs or cache, and has no server of its own that
ever sees it.

</details>

<details>
<summary><b>Does it run on macOS or Linux?</b></summary>

Both, as experimental builds (see [Downloads](#downloads)), macOS on Apple Silicon and Intel. On
macOS, videos don't play yet, desktop notifications are new, and the camera is an
experiment (Settings → Experimental → Cameras on macOS).

</details>

<details>
<summary><b>There's a black bar at the top and clicks land below the pointer</b></summary>

Some older graphics drivers (often Intel HD Graphics on Windows) draw a window without Windows'
frame in the wrong place. RustCord checks for this when it starts and switches to Windows' own
title bar by itself; you can also switch it in Settings → System → Use Windows' Title Bar.

</details>

<details>
<summary><b>The window stays empty or looks wrong on Windows</b></summary>

RustCord draws its windows with Direct3D 11 there, and with OpenGL where that isn't to be had. If
your graphics driver gets it wrong, start RustCord with OpenGL and
[tell which graphics card you have](https://github.com/VRonGitHub/RustCord/issues):

```sh
rustcord.exe --opengl
```

</details>

<details>
<summary><b>Can I use my Vencord plugins?</b></summary>

Not directly. Vencord plugins patch Discord's web code, which RustCord doesn't have. Popular
ones are ported to [Rencord](#rencord) by hand: **Settings → Rencord Plugins → Import from Vencord…**
switches on those you use, with your settings. Vencord/BetterDiscord themes work for colours.

</details>

<details>
<summary><b>Why does it look exactly like Discord?</b></summary>

That's the point: the same Discord you know, without the browser underneath. Sizes, colours,
icons and behaviour are taken from Discord's web client and rebuilt natively.

</details>

## 🤝 Contributing

Bug reports, ideas and pull requests are welcome: open an
[issue](https://github.com/VRonGitHub/RustCord/issues) to start. Before a pull request, please run:

```sh
cargo test --workspace
cargo clippy --workspace
```

By contributing you agree that your contribution is released under the project's licence, and that it
may move to GPL-3.0 with RustCord (see [CONTRIBUTING.md](CONTRIBUTING.md#licence)).

Found a security problem? Please [report it privately](https://github.com/VRonGitHub/RustCord/security/advisories/new)
instead of opening an issue (see [SECURITY.md](SECURITY.md)).

## ⭐ Star History

<a href="https://star-history.com/#VRonGitHub/RustCord&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=VRonGitHub/RustCord&type=Date&theme=dark">
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=VRonGitHub/RustCord&type=Date">
    <img alt="Star history of RustCord" src="https://api.star-history.com/svg?repos=VRonGitHub/RustCord&type=Date">
  </picture>
</a>

## 📜 License

RustCord is released under the [PolyForm Noncommercial License 1.0.0](LICENSE):

- ✅ Use it, change it and share it for free, for anything noncommercial.
- ✅ Credit is required: every copy and every project built on RustCord's code must keep this line:
  `Required Notice: Copyright (c) 2026 VRonGitHub (https://github.com/VRonGitHub/RustCord)`
- ❌ No commercial use: you may not sell RustCord or a version of it, or use it to make money.

The voice crate (`crates/voice`) is adapted from an MIT-licensed project and stays under
MIT OR Apache-2.0 (see its [NOTICE](crates/voice/NOTICE.md)). Third-party code and assets keep
their own licences: see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Discord's name, logo,
artwork and fonts belong to Discord Inc. and its licensors and aren't covered by RustCord's licence.

<div align="center">
<sub>Made with 🦀 and Rust. Not affiliated with Discord Inc.</sub>
</div>
