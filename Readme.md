# Weylus — Windows 10/11 + iPad / Apple Pencil Edition

> **衍生开源说明 / Fork Attribution**
>
> 本仓库是基于 **[H-M-H/Weylus](https://github.com/H-M-H/Weylus)**（原始项目）与
> **[electronstudio/WeylusCommunityEdition](https://github.com/electronstudio/WeylusCommunityEdition)**（社区增强版）的深度修改版本。
> This is an open-source derivative of H-M-H/Weylus and electronstudio/WeylusCommunityEdition.
> 许可证遵循 **AGPL-3.0-or-later**（部分贡献代码 BSD-3-Clause），详见 [`LICENSE`](./LICENSE) 与 [`CONTRIBUTORS`](./CONTRIBUTORS)；
> 随二进制分发的 FFmpeg 说明见 [`THIRD-PARTY-NOTICES.md`](./THIRD-PARTY-NOTICES.md)。

用 iPad + Apple Pencil 无线串流 Windows 屏幕并进行低延迟压感手写/绘画：网页端零安装（Safari 直接打开或「添加到主屏幕」），Windows 端提供中文 **Tauri 2 原生控制台**（双击运行、自动后台托管服务、二维码连接、全程零 CMD 黑窗）。

## ✨ 相比上游本分支的主要增强

- **Windows 体验现代化**：Per-Monitor V2 DPI 感知、触控/键盘边界保护、现代化构建脚本（本地锁定 TypeScript 编译器、预编译 FFmpeg 缓存及 SHA-256 校验）。
- **Apple Pencil 手写与绘画手感**：
  - 压感曲线（linear/soft/firm/custom + gamma 微调）与最小压感阈值；
  - 手写笔优先（pen-priority）防手掌误触状态机、修饰键精确跟踪释放；
  - 悬浮可关闭的压感光标、基于 `requestAnimationFrame` 的移动合并降低输入队列拥塞。
- **播放与编码**：支持 H.264（默认推荐，Constrained Baseline）/ HEVC / VP9 / AV1 格式选择与码率/分辨率预设、单边有界 PTS、播放头追帧自愈与背压监控、MSE 编码能力检测徽章；详细诊断日志无损回传与「运行日志」排障面板。
- **Tauri 2 中文控制台**（`desktop-control/`）：
  - 原生窗口，隐藏控制台拉起 `weylus.exe`（`CREATE_NO_WINDOW`，无黑窗），关闭窗口自动清理托管子进程；
  - 连接二维码、IPv4/IPv6 模式切换（新用户默认 IPv4）、编码器下拉（CPU / NVENC / MediaFoundation 等）、中文「实时运行日志」同步落盘 `WeylusControl-server.log`；
  - 支持 `WeylusControl.exe --stop-server` **无窗静默停止**参数，桌面快捷方式一键停止服务不弹黑框。
- **Phase 3 网络与交互体验**：
  - **无刷新原地自动重连状态机**：共享 socket 槽位、旧连接迟到回调隔离、`onerror`/`onclose` 单锁防重复调度、切回前台/网络恢复立即重连、**5 秒 WebSocket 握手超时**防止防火墙静默丢包卡死、重连后完整重发配置与播放状态；
  - **分级连接横幅**：前 4 次失败为蓝色轻提示（无按钮），连续 5 次握手失败才变红并显示「立即重连」；连接成功立即隐藏；
  - **自定义悬浮快捷工具栏**：可拖动（把手局部事件零泄漏）、可折叠，含撤销/重做/画笔/橡皮与 `Shift`/`Ctrl`/`Alt` 锁定键（断线/失焦自动释放）；
  - **可选双指手势**（缩放/平移/可选轻点撤销，默认关闭防误触）与侧栏整合的实时码率统计；自适应 `em` 中文排版与外置窄细抽屉拉手。

## 🚀 快速开始（普通用户无需编译）

1. 到本仓库的 **GitHub Releases** 页面下载最新预发布版的 `Weylus-Control-Win-x64-*.zip` 便携压缩包。
2. 解压到任意目录（例如桌面或 `C:\Tools\Weylus`），**保持压缩包内所有 `.dll` 与两个 `.exe` 在同一目录**。
3. 双击 **`WeylusControl.exe`**：
   - 首次运行 Windows SmartScreen 若提示「Windows 已保护你的电脑」，点 **「更多信息」→「仍要运行」**（本项目未购买商业代码签名证书）；
   - 首次启动 Windows 防火墙提示时请允许访问（默认端口 **`18081`**）。
4. 在 Tauri 窗口内确认设置（新用户默认 **IPv4 + 端口 18081 + CPU H.264 Baseline + 自动启动**），iPad 与电脑连接同一局域网后：
   - 用 iPad 相机或 Safari 扫窗口里的二维码，或直接输入窗口显示带访问码的链接；
   - 建议先在 iPad 侧栏把「编码格式」选为 **H.264（最兼容）**、「分辨率预设」选 **1080P**；如需全屏 App 体验可用 Safari 分享菜单的「添加到主屏幕」。
5. 停止服务：关闭控制台窗口会自动停止它托管的服务；也可运行 `WeylusControl.exe --stop-server`（静默无窗口）。

## ⚠️ 已知限制（如实说明）

- **NVENC 与 iPad Safari 不兼容**：实测 NVENC 输出的 H.264（即便 Baseline + VBR 并剥离 filler NAL）会被 iPad Safari MSE 硬解器拒绝（`decode error code=3`）。因此 NVENC 在 Tauri 下拉中标注为**仅供 PC 浏览器测试**，iPad 默认推荐 **CPU 软编（libx264 Baseline）**；也可自行尝试 Windows 原生 **MediaFoundation** 硬编。
- **VP9 / AV1**：部分 iPad 系统 `isTypeSupported` 返回 true 但 MSE 硬解仍可能 `code=3` 失败；遇到问题切回 H.264。
- **校园网/企业网隔离**：若 iPad 能打开网页但连不上，优先检查 AP 隔离/客户端隔离、防火墙 18081 入站规则；校园网纯 IPv6 环境可在控制台切换绑定模式为 IPv6。
- **再分发二进制要求**：自行分发自编译二进制若附带 FFmpeg 预编译库，请一并附带 `LICENSE`、`FFmpeg-LICENSE.txt` 与 `THIRD-PARTY-NOTICES.md`（官方 Releases 压缩包已自动包含）。

## 🛠️ 从源码构建（开发者）

环境要求：Windows 10/11、Visual Studio Build Tools（含 C++ 桌面开发组件与 MSVC）、Rust stable（`x86_64-pc-windows-msvc`）、Node.js 20+ / npm、Python 3。脚本会自动下载并校验预编译 FFmpeg 8.0.1（无需本地编译 FFmpeg）。

```powershell
# 1. 编译主程序 weylus.exe（含本地 tsc 类型检查、FFmpeg 校验、17 项 Rust 测试与 CLI 冒烟）
powershell -ExecutionPolicy Bypass -File .\scripts\build-windows.ps1 -Release -RunTests

# 2. 编译 Tauri 2 控制台（产出 weylus-control.exe）
cd desktop-control
npm install
npm run tauri -- build --no-bundle
```

> 提示：部分安全软件（如火绒等）会拦截工作区内构建脚本程序或合成指针设备创建。脚本默认将 Cargo 编译缓存放到 `%LOCALAPPDATA%\Weylus\cargo-target`，构建产出的可独立运行镜像目录位于 `%LOCALAPPDATA%\Weylus\dist\release`（在仓库外运行 `weylus.exe` 可避免被拦截）。详见 [`docs/build-windows.md`](./docs/build-windows.md)。

## 📚 设计评估与文档

- 一键构建与排障指南：[`docs/build-windows.md`](./docs/build-windows.md)
- Phase 3 iPad 体验功能说明：[`docs/p3-ipad-features.md`](./docs/p3-ipad-features.md)
- 上游 PR 评估与取舍记录：[`docs/upstream-pr-assessment.md`](./docs/upstream-pr-assessment.md)

---

**Please checkout my new project [Inara](https://github.com/electronstudio/desktop_remote_mobile_companion) - it does some of the same things Weylus does!**

# Weylus Community Edition

## New: Discord

[Unofficial room to chat other Weylus users](https://discord.gg/cU88m9ubqP)

## Flatpak now available

https://flathub.org/apps/io.github.electronstudio.WeylusCommunityEdition

## Note for MacOS

After unzipping, run:

    sudo xattr -dr com.apple.quarantine ~/Downloads/Weylus.app

## Community Edition adds these patches

* Commits from Weylus master that improve Wayland and iOS compatibility.
* [feat: support stylus pressure in macos](https://github.com/H-M-H/Weylus/pull/289)
* [~~Always render square QR code so it can be read~~](https://github.com/H-M-H/Weylus/pull/236) merged by master
* [~~fix scroll direction problems in uinput~~](https://github.com/H-M-H/Weylus/pull/215) merged by master 
* [~~Use WinAPI to simulate pointermovements](https://github.com/H-M-H/Weylus/pull/128) merged by master
* [~~Modify write_video_packet prototype](https://github.com/H-M-H/Weylus/pull/273) merged by master
* [Linux build fixes](https://github.com/electronstudio2/Weylus/tree/build-fixes)
* [~~Create helper window in main thread~~](https://github.com/H-M-H/Weylus/pull/282) merged by master

As you can see, we have been quite successful at getting patches upstreamed!  There are
still these two remaining but we arent currently including them due to merge conflicts and
lack of testing:

* [new frontend: click-to-reconnect + accurate coordinates on HiDPI pad](https://github.com/H-M-H/Weylus/pull/290)
* [feat: virtual keyboard](https://github.com/H-M-H/Weylus/pull/291)


![Build](https://github.com/H-M-H/Weylus/workflows/Build/badge.svg)

Weylus turns your tablet or smart phone into a graphic tablet/touch screen for your computer!

Weylus in action with [Xournal++](https://github.com/xournalpp/xournalpp):

![Weylus in action](In_action.gif)

## Table of Contents
* [Features](#features)
* [Installation](#installation)
    * [Packages](#packages)
* [Running](#running)
    * [Fullscreen](#fullscreen)
    * [Keyboard Input](#keyboard-input)
    * [Automation](#automation)
    * [Linux](#linux)
        * [Wayland](#wayland)
        * [Hardware Acceleration](#hardware-acceleration)
        * [Weylus as Second Screen](#weylus-as-second-screen)
            * [Intel GPU on Xorg with Intel drivers](#intel-gpu-on-xorg-with-intel-drivers)
            * [Dummy Plugs](#dummy-plugs)
            * [Other Options](#other-options)
        * [Encryption](#encryption)
    * [macOS](#macos)
        * [Hardware Acceleration](#hardware-acceleration-1)
    * [Windows](#windows)
        * [Hardware Acceleration](#hardware-acceleration-2)
* [Building](#building)
    * [Windows (MSVC, prebuilt FFmpeg)](#windows-msvc-prebuilt-ffmpeg)
    * [Docker](#docker)
* [How does this work?](#how-does-this-work)
    * [Stylus/Touch](#stylustouch)
    * [Screen mirroring & window capturing](#screen-mirroring--window-capturing)
* [FAQ](#faq)

## Features
- Control your mouse with your tablet
- Mirror your screen to your tablet
- Send keyboard input using physical keyboards
- Hardware accelerated video encoding

The above features are available on all Operating Systems but Weylus works best on Linux. Additional
features on Linux are:
- Support for a stylus/pen (supports pressure and tilt)
- Multi-touch: Try it with software that supports multi-touch, like Krita, and see for yourself!
- Capturing specific windows and only drawing to them
- Faster screen mirroring
- Tablet as second screen

## Installation
Just grab the latest release for your OS from the
[releases page](https://github.com/electronstudio/WeylusCommunityEdition/releases) and install it on your computer. No apps
except a modern browser (Firefox 80+, iOS/iPadOS 13+) are required on your tablet. **If you run
Linux make sure to follow the instructions described [here](#linux) to enable uinput for features
like pressure sensitivity and multitouch!**

### Packages

https://flathub.org/apps/io.github.electronstudio.WeylusCommunityEdition

## Running
Start Weylus, preferably set an access code in the access code box and press the Start button. This
will start a webserver running on your computer. To control your computer with your tablet you need
to open the url `http://<address of your computer>:<port set in the menu, default is 1701>`, if
possible Weylus will display to you the url you need to open and show a QR code with the encoded
address. If you have a firewall running make sure to open a TCP port for the webserver (1701 by
default) and the websocket connection (9001 by default).

On many Linux distributions this is done with ufw:
```
sudo ufw allow 1701/tcp
sudo ufw allow 9001/tcp
```

Please only run Weylus in networks you trust as there is no encryption to enable minimal latencies.

### Fullscreen
You may want to add a bookmark to your home screen on your tablet as this enables running Weylus in
full screen mode (on iOS/iPadOS this needs to be done with Safari). If you are not on iOS/iPadOS
there is a button to toggle full screen mode.

### Keyboard Input
Weylus supports keyboard input for physical keyboards, so if you have a Bluetooth keyboard, just
connect it to your tablet and start typing. Due to technical limitations onscreen keyboards are not
supported.

### Automation
Weylus provides some features to make automation as convenient as possible. There is a command-line
interface; `--no-gui` for example starts Weylus in headless mode without a gui. For more options see
`weylus --help`. If you want to run a specific script e.g., once a client connects to your computer
you can do so by parsing the log Weylus generates. You may want to enable more verbose logging by
setting the environment variable `WEYLUS_LOG_LEVEL` to `DEBUG` or `TRACE` as well as
`WEYLUS_LOG_JSON` to `true` to enable easily parseable JSON logging.

### Linux
Weylus uses the `uinput` interface to simulate input events on Linux. **To enable stylus and
multi-touch support `/dev/uinput` needs to be writable by Weylus.** To make `/dev/uinput`
permanently writable by your user, run:
```sh
sudo groupadd -r uinput
sudo usermod -aG uinput $USER
echo 'KERNEL=="uinput", MODE="0660", GROUP="uinput", OPTIONS+="static_node=uinput"' \
| sudo tee /etc/udev/rules.d/60-weylus.rules
```

Then, either reboot, or run

```sh
sudo udevadm control --reload
sudo udevadm trigger
```

then log out and log in again. To undo this, run:

```sh
sudo rm /etc/udev/rules.d/60-weylus.rules
```

This allows your user to synthesize input events system-wide, even when another user is logged in.
Therefore, untrusted users should not be added to the uinput group.

#### Wayland
Weylus offers experimental support for Wayland. Installing `pipewire` and `xdg-desktop-portal` as
well as one of:
- `xdg-desktop-portal-gtk` for GNOME
- `xdg-desktop-portal-kde` for KDE
- `xdg-desktop-portal-wlr` for wlroots-based compositors like Sway
is required.

There are still some things that do not work:
- input mapping for windows
- displaying proper window names
- capturing the cursor

#### Hardware Acceleration
On Linux Weylus supports hardware accelerated video encoding through the Video Acceleration API
(VAAPI) or Nvidia's NVENC. By default hardware acceleration is disabled as quality and stability of
the hardware encoded video stream varies widely among different hardware and sufficient quality can
not be guaranteed. If VAAPI is used it is possible to select a specific driver by setting the
environment variable `LIBVA_DRIVER_NAME`. You can find possible values with the command
`ls /usr/lib/dri/ | sed -n 's/^\(\S*\)_drv_video.so$/\1/p'`. On some distributions the drivers may
not reside in `/usr/lib/dri` but for example in `/usr/lib/x86_64-linux-gnu/dri` and may not be found
by Weylus. To force Weylus to search another directory for drivers, the environment variable
`LIBVA_DRIVERS_PATH` can be set.
Additionally you can specify the VAAPI device to use by setting `WEYLUS_VAAPI_DEVICE`; by default
devices can be found in `/dev/dri`. On some systems this is not optional and this variable must be
set. If VAAPI doesn't work out of the box for you, have a look into `/dev/dri`, often setting
`WEYLUS_VAAPI_DEVICE=/dev/dri/renderD129` is already the solution. Note that you may need to install
the driver(s) first.

Nvidias NVENC is very fast but delivers a video stream of noticeably lower quality (at least on my
GeForce GTX 1050 Mobile GPU) but more recent GPUs should provide higher quality. For this to work
nvidia drivers need to be installed.

#### Weylus as Second Screen
There are a few possibilities to use Weylus to turn your tablet into a second screen.

##### Intel GPU on Xorg with Intel drivers
Intel's drivers support creating virtual outputs that can be configured via xrandr.

But first a word of warning: The following configuration may break starting the X server. This means
you might end up without a graphical login or X may get stuck and just display a black screen. So
make sure you know what you are doing or are at least able to recover from a broken X server.

You will need to install the `xf86-video-intel` driver and create the file
`/etc/X11/xorg.conf.d/20-intel.conf` with the following contents:
```text
Section "Device"
    Identifier "intelgpu0"
    Driver "intel"

    # this adds two virtual monitors / devices
    Option "VirtualHeads" "2"

    # if your screen is flickering one of the following options might help
    # Option "TripleBuffer" "true"
    # Option "TearFree"     "true"
    # Option "DRI"          "false"
EndSection
```
After a reboot `xrandr` will show two additional monitors `VIRTUAL1` and `VIRTUAL2` and can be used
to configure them. To activate `VIRTUAL1` with a screen size of 1112x834 and a refresh rate of 60
fps the following commands can be used:
```console
> # this generates all input parameters xrandr needs
> #from a given screen resolution and refresh rate
> gtf 1112 834 60

  # 1112x834 @ 60.00 Hz (GTF) hsync: 51.78 kHz; pclk: 75.81 MHz
  Modeline "1112x834_60.00"  75.81  1112 1168 1288 1464  834 835 838 863  -HSync +Vsync
> # setup the monitor
> xrandr --newmode "1112x834_60.00"  75.81  1112 1168 1288 1464  834 835 838 863  -HSync +Vsync
> xrandr --addmode VIRTUAL1 1112x834_60.00
> xrandr --output VIRTUAL1 --mode 1112x834_60.00
> # check if everything is in order
> xrandr
```
Now you should be able to configure this monitor in your system setting like a regular second
monitor and for example set its position relative to your primary monitor.

After setting up the virtual monitor start Weylus and select it in the capture menu. You may want to
enable displaying the cursor in this case. That is it!

##### Dummy Plugs
Weylus detects if you use multiple monitors and you can select the one you want to mirror. So if you
want to use Weylus as a second screen you could just buy another monitor. Obviously this is
pointless as if you already bought that monitor, there is no need to use Weylus! This is where so
called **HDMI/Displayport/VGA Dummy Plugs** come in handy. These are small devices that pretend to
be a monitor but only cost a fraction of the price of an actual monitor.

Once you have bought one and plugged it into your computer you can configure an additional screen
just like you would do with an actual one and then use Weylus to mirror this virtual screen.

##### Other Options
The following is untested/incomplete, feel free to do more research and open a pull request to
expand documentation on this!
- On Wayland with sway there is `create_output` which can be used to [create headless
  outputs](https://github.com/swaywm/sway/releases/tag/1.5), unfortunately it is not documented how
  to actually do that: https://github.com/swaywm/sway/issues/5553
- On Wayland with GNOME recently there has been added an option to [create virtual monitors with
  mutter](https://gitlab.gnome.org/GNOME/mutter/-/merge_requests/1698)

#### Encryption
By default Weylus comes without encryption and should only be run on networks you trust. If this is
not the case it's strongly advised to set up a TLS proxy. One option is to use
[hitch](https://hitch-tls.org/), an example script that sets up encryption is located at
`weylus_tls.sh`.
But any TLS proxy should work just fine.

Note that the mentioned script works by creating a self-signed certificate. This means your browser
will most likely display a scary looking but completely unfounded message telling you how incredibly
dangerous it is to trust the certificate you yourself just created; this can be safely ignored!

In case you are using Firefox: There is a [bug](https://bugzilla.mozilla.org/show_bug.cgi?id=1187666)
that prevents users from accepting self-signed certificates for websocket connections. A workaround
is to directly open the websocket connection via the URL bar and accept the certificate there. After
accepting the connection will of course fail as the browser expects https and not wss as protocol.

Sadly this solution is anything but frictionless and I am unhappy with the current state of affairs.
This is also another reason why encryption is not enabled by default, self-signed certificates are
just too painful to handle nowadays. I'd gladly welcome any proposals to improve the situation!

### macOS
Weylus needs some permissions to work properly, make sure you enable:
- Incoming connections
- Screen capturing
- Controlling your desktop

#### Hardware Acceleration
Weylus can make use of the Videotoolbox framework on macOS for hardware acceleration. In my tests
the video quality has been considerably worse than that using software encoding and thus
Videotoolbox is disabled by default.

### Windows

#### Hardware Acceleration
Weylus can make use of Nvidias NVENC as well as Microsoft's MediaFoundation for hardware accelerated
video encoding. Due to widely varying quality it is disabled by default.

## Building

### Windows (MSVC, prebuilt FFmpeg)

On Windows 10/11 x64 the recommended path uses Visual Studio Build Tools (MSVC C++ workload and a
Windows SDK), Rust's `x86_64-pc-windows-msvc` toolchain, Node.js >= 18, and a pinned prebuilt FFmpeg
package. It does not require global `tsc`, NASM, `make`, or Bash:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build-windows.ps1 -Release
```

The script runs `npm ci` with the committed `package-lock.json` (TypeScript `5.9.3`), verifies the
SHA-256 of FFmpeg `8.0.1` from the persistent `GyanD/codexffmpeg` GitHub release, imports `vcvars64.bat`,
builds with `--features ffmpeg-system`, and stages `weylus.exe` plus its DLLs under
`target/weylus-windows/release/`. Omit `-Release` for a debug build. To avoid endpoint/anti-ransomware
software blocking unsigned build scripts spawned inside the workspace, the script places Cargo's
build target cache under `%LOCALAPPDATA%\Weylus\cargo-target\<checkout-hash>` by default; pass
`-CargoTargetDir .\target` to keep it in the repository's `target/` directory. See
[`docs/build-windows.md`](docs/build-windows.md) for all options and manual build details.

### Source builds

To build Weylus from source you need Rust, Node.js/npm (for local TypeScript), make, git, a C compiler,
and on non-Windows source FFmpeg builds also nasm and bash. Run `npm ci` once after cloning. `cargo
build` builds the project in debug mode; for a release build run `cargo build --release`. On Linux
some additional dependencies are required to build Weylus. On Debian or Ubuntu they can be installed via:
```sh
apt-get install -y libx11-dev libxext-dev libxft-dev libxinerama-dev libxcursor-dev libxrender-dev \
libxfixes-dev libxtst-dev libxrandr-dev libxcomposite-dev libxi-dev libxv-dev autoconf libtool-bin \
nvidia-cuda-dev pkg-config libdrm-dev libpango1.0-dev libgstreamer1.0-dev \
libgstreamer-plugins-base1.0-dev libdbus-1-dev
```

On Fedora, they can be installed via:
```sh
sudo dnf install libXext-devel libXft-devel libXinerama-devel libXcursor-devel libXrender-devel \
libXfixes-devel libXtst-devel libXrandr-devel libXcomposite-devel libXi-devel libXv-devel autoconf libtool \
pkg-config libdrm-devel pango-devel gstreamer1-devel \
gstreamer1-plugins-base-devel dbus-devel nasm npm
```
After Node.js and npm are installed, install the project's exact local TypeScript toolchain by:
```sh
npm ci
```

The Cargo build script invokes `node_modules/typescript/bin/tsc` through Node and never requires or
uses a global `tsc` installation.

Note that building for the first time may take a while as by default ffmpeg needs to be built. On
Windows only msvc is supported as C compiler for native builds; it is, however, possible to cross
compile on Linux for Windows using minGW. Native Windows MSVC source builds refuse to use WSL
`System32\bash.exe`; set `WEYLUS_BASH` to a suitable MSYS2/Git Bash executable or use the prebuilt
Windows script above.

In case you do not want to build ffmpeg and libx264 via the supplied build script you can create the
directory `deps/dist_<target_os>` (for example `deps/dist_windows` or `deps/dist_linux`) yourself and
copy static ffmpeg libraries built with support for libx264 and a static version of libx264 into
`deps/dist_<target_os>/lib`. Additional `deps/dist_<target_os>/include` needs to be filled with ffmpeg's
include header files. For hardware acceleration to work ffmpeg needs to be built with additional
flags depending on your OS: consult `FFMPEG_EXTRA_ARGS` in `deps/build.sh` for details. Furthermore,
for VAAPI on Linux a static version of libva is required as well.

Without `ffmpeg-system`, the build script only skips building FFmpeg when `deps/dist_<target_os>` already
exists; a partial or interrupted cache directory is treated as present, so remove it before rebuilding.

Alternatively passing `--features ffmpeg-system` to cargo will build Weylus using the system's
version of ffmpeg. This is disabled by default for compatibility reasons, on newer systems this
should not pose a problem and using the system libraries is advised.

### Docker
It is also possible to build the Linux version inside a docker container. The Dockerfile used is
located at [docker/Dockerfile](docker/Dockerfile). This is also how the official release is built.
Building works like
this:
```console
docker run -it hhmhh/weylus_build bash
root@f02164dbfa18:/# git clone https://github.com/H-M-H/Weylus
Cloning into 'Weylus'...
remote: Enumerating objects: 10, done.
remote: Counting objects: 100% (10/10), done.
remote: Compressing objects: 100% (7/7), done.
remote: Total 827 (delta 1), reused 6 (delta 0), pack-reused 817
Receiving objects: 100% (827/827), 5.38 MiB | 7.12 MiB/s, done.
Resolving deltas: 100% (431/431), done.
root@f02164dbfa18:/# cd Weylus/
root@f02164dbfa18:/Weylus# cargo deb
   Compiling
   ...
```
Once the build is finished you can for example copy the binary from the container to your file
system like this:
```sh
docker cp f02164dbfa18:/Weylus/target/release/weylus ~/some/path/weylus
```
The .deb is located at `/Weylus/target/debian/`.  Please note that the container ID will most likely
not be `f02164dbfa18` if you run this yourself, replace it accordingly.

## How does this work?
### Stylus/Touch
Modern browsers expose so called
[PointerEvents](https://developer.mozilla.org/en-US/docs/Web/API/PointerEvent) that can convey not
only mouse but additionally stylus/pen and touch information. Weylus sets up a webserver with the
corresponding javascript code to capture these events. The events are sent back to the server using
websockets.
Weylus then processes these events using either the generic OS independent backend, which only
supports controlling the mouse or on Linux the uinput backend can be used. It makes use of the
uinput Linux kernel module which supports creating a wide range of input devices including mouse,
stylus and touch input devices.

### Screen mirroring & window capturing
Either the generic backend is used which is less efficient and only captures the whole screen or on
Linux xlib is used to connect to the X-server and do the necessary work of getting window
information and capturing the window/screen. To make things fast the "MIT-SHM - The MIT Shared
Memory Extension" is used to create shared memory images using `XShmCreateImage`. If Wayland instead
of X11 is running, PipeWire and GStreamer is used to capture the screen. The images captured are
then encoded to a video stream using ffmpeg. Fragmented MP4 is used as container format to enable
browsers to play the stream via the Media Source Extensions API. The video codec used is H.264 as
this is widely supported and allows very fast encoding as opposed to formats like AV1. To minimize
dependencies ffmpeg is statically linked into Weylus.

## FAQ
Q: Why does the page not load on my tablet and instead I get a timeout?<br>
A: There probably is some kind of firewall running, make sure the ports Weylus uses are opened.

Q: Why do I get the error `ERROR Failed to create uinput device: CError: code...`?<br>
A: uinput is probably misconfigured, have you made sure to follow all instructions and logged out
and in again? You may also be running a very old kernel that does not support the required features.
In that case try to upgrade your system or use a newer one.

Q: Why is the "Capture" drop down empty and the screen not mirrored?<br>
A: It is possible that only the port for the webserver but not the websocket has been opened, check
that both ports have been opened.

Q: Why can I not select any windows in the "Capture" drop down and only see the whole screen.<br>
A: If you are running Weylus on MacOS or Windows this feature is unfortunately not implemented. On
Linux it is possible that your window manager does not support
[Extended Window Manager Hints](https://specifications.freedesktop.org/wm-spec/latest/) or that you
need to activate them first, like for XMonad.

Q: Do I have to follow the instructions to setup Weylus as second screen too?<br>
A: No, this is strictly optional.

Q: Why am I unable to connect my tablet to the URL displayed by Weylus?<br>
A: It is possible that your computer and WiFi connected tablet are on different networks, make sure
they are on the same network.

Q: Why does this not run on Firefox for Android?<br>
A: Actually it does, just make sure Firefox version 80+ is installed.

Q: Why does this not run under Chrome on my iPad?<br>
A: Chrome lacks some features for video streaming on iPadOS/iOS, try Firefox or Safari.

Q: Why won't my cursor move in osu! ?<br>
A: Try disabling raw input.

Q: Can I use Weylus even if there is no WiFi?<br>
A: Probably yes! Most tablets permit setting up a WiFi hotspot that can be used to connect your
computer and tablet. Alternatively there is USB tethering too, which can be used to setup a peer to
peer connection between your tablet and computer over USB. Another method for Android devices is to
setup a socket connection with
[adb](https://developer.android.com/studio/command-line/adb#Enabling):
```console
adb reverse tcp:1701 tcp:1701
adb reverse tcp:9001 tcp:9001
```
Like that you can connect from your Android device to Weylus with the URL: `http://127.0.0.1:1701`.

Weylus only requires that your devices
are connected via the Internet Protocol and that doesn't necessarily imply WiFi.

---

[![Packaging status](
https://repology.org/badge/vertical-allrepos/weylus.svg
)](https://repology.org/project/weylus/versions)
