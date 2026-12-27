# Building Weylus on Windows (MSVC)

This document describes the reproducible Windows 10/11 x64 build path maintained for
`WeylusCommunityEdition`. It produces a native MSVC `weylus.exe` with local, lockfile-pinned
TypeScript and a checksum-verified prebuilt FFmpeg. It keeps the existing CLI (`--no-gui`, `--web-port`,
`--access-code`, etc.) and Cargo features (`ffmpeg-system`, `va-static`, `bench`) unchanged.

## 1. Prerequisites

Install these once:

1. **Visual Studio Build Tools 2022 or newer** (or full Visual Studio with C++):
   - Workload: **Desktop development with C++**.
   - Components: MSVC x64/x86 build tools and a Windows 10 or Windows 11 SDK.
   - `vswhere.exe` must be present (installed automatically by Visual Studio Installer).
   - Verified locally with VS 18 BuildTools (MSVC `14.50.35717`, compiler `19.50.35730`, SDK `10.0.26100.0`).
2. **Rust stable MSVC toolchain** (not the GNU toolchain):
   ```powershell
   rustup default stable-x86_64-pc-windows-msvc
   ```
3. **Node.js >= 18 with npm** (`node.exe` and `npm.cmd` on `PATH`). Global `typescript` is not needed.
4. Standard Windows 10/11 inbox tools:
   - `curl.exe` (or PowerShell `Invoke-WebRequest` fallback).
   - `C:\Windows\System32\tar.exe` (Windows bsdtar/libarchive, used explicitly for ZIP extraction).

You do **not** need `choco`, global `tsc`, NASM, GNU `make`, Git Bash, or WSL for the default prebuilt
FFmpeg build.

## 2. One-click build

From the repository root in PowerShell (no elevated prompt required):

```powershell
# Release build (recommended for tablet drawing)
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build-windows.ps1 -Release

# Debug build (default)
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build-windows.ps1
```

The script performs the following steps in order and fails on the first nonzero exit code:

1. Locates a Visual Studio installation with the MSVC x64 C++ toolset via `vswhere.exe` and imports
   `vcvars64.bat` (`PATH`, `INCLUDE`, `LIB`, SDK paths) into its process environment.
2. Resolves and verifies the prebuilt FFmpeg package, downloading it if it is not already cached.
3. Runs `npm ci --ignore-scripts` (locked to `package-lock.json`) and `npm run typecheck` using the
   project's exact `typescript` devDependency (`5.9.3`).
4. Runs `cargo check --locked --features ffmpeg-system` (unless `-SkipCargoCheck`) and
   `cargo build --locked --features ffmpeg-system` (`--release` when `-Release` is given).
5. Copies `weylus.exe`, the FFmpeg runtime DLLs, and `FFmpeg-LICENSE.txt` into a self-contained output
   directory.
6. Runs smoke checks with the FFmpeg cache directory **removed from `PATH`** to prove the staged folder
   is self-contained:
   - `weylus.exe --version`
   - `weylus.exe --print-lib-js` (verifies non-empty embedded frontend script and `function run`)
   - `weylus.exe --no-gui --bind-address 127.0.0.1 --web-port 0` started for 3 seconds and then cleanly
     terminated (verifies headless startup and HTTP listener bind on an ephemeral port).

Default staged output:

- Release: `target\weylus-windows\release\weylus.exe`
- Debug: `target\weylus-windows\debug\weylus.exe`

Run from the staged directory so the DLLs sit next to the executable:

```powershell
.\target\weylus-windows\release\weylus.exe
# or headless mode (example: open http://<PC-LAN-IP>:1701 on iPad Safari)
.\target\weylus-windows\release\weylus.exe --no-gui --access-code 123456 --web-port 1701
```

Open the firewall for TCP port `1701` on your trusted LAN if prompted. iPad Safari can be added to the
home screen for full-screen PWA-style use.

## 3. Script parameters

All parameters are optional and combinable:

| Parameter | Meaning |
| --- | --- |
| `-Release` | Build the Cargo release profile instead of debug. |
| `-FfmpegDir <path>` | Use an existing extracted `ffmpeg-*-full_build-shared` directory containing `include`, `lib`, and `bin` (skips download/extraction). |
| `-CargoTargetDir <path>` | Cargo target directory. Default is `%LOCALAPPDATA%\Weylus\cargo-target\<repo-path-hash>`; pass `.\target` to use the repository `target/` folder. |
| `-OutDir <path>` | Staging folder for `weylus.exe` and DLLs. Defaults to `target\weylus-windows\<profile>` (relative paths resolve from the repository root). |
| `-SkipNpmCi` | Reuse existing `node_modules` (fails if local TypeScript is not installed). |
| `-SkipCargoCheck` | Skip the separate `cargo check` pass (useful in CI). |
| `-SkipSmokeTest` | Skip running the staged executable. |
| `-RunTests` | Also run `cargo test --locked --features ffmpeg-system` after `cargo build`. |

### Runtime capture and encoder options (Phase 1 / Phase 2)

- Windows capture uses the native per-monitor DXGI Desktop Duplication module (`win_dxgi.rs`), matching
  outputs across adapters by `HMONITOR` and reusing a staging texture. Idle desktop `Timeout` is treated
  as normal and never rebuilt blindly; mode/access loss triggers bounded retry recovery.
- Windows encoder CLI flags (all opt-in, existing flags unchanged): `--try-nvenc` (NVENC system-memory
  NV12, p1 / ull / zerolatency / CBR VBV bounds), `--try-mediafoundation` (low-delay MF with fixed frame
  rate metadata), and newly added `--try-qsv` / `--try-amf` (low-delay QSV/AMF with automatic fallback
  to `libx264` if hardware/runtime is unavailable). In the GUI these appear as NVENC, QSV, AMF checkboxes
  alongside MediaFoundation.
- Safari playback automatically catches up playback rate once buffer backlog exceeds 80 ms and seeks
  toward the live edge above 350 ms (aggressive seeking enabled). The settings page shows live backlog ms.
- Pen input runs under Per-Monitor V2 DPI awareness in physical virtual-screen coordinates, applies
  coalesced pointer samples, supports selectable pressure curves (`linear`, `soft`, `firm`, `custom` gamma)
  and pen-priority palm rejection.

## 4. Why Cargo's target directory defaults outside the repository

Some Windows endpoint security / anti-ransomware products intercept process-spawn and file operations
of unsigned executables located inside specific workspace folders.

On a real Windows 11 host running **Huorong Internet Security** (`HipsDaemon`, kernel `sysdiag`, and
`HRWSCCtrl` / `wsctrlsvc.exe`), placing Cargo's target directory inside the workspace caused both of
these deterministic failures:

- `fltk-sys 1.5.22` running `git apply ../fltk.patch` inside Cargo's registry failed with
  `unable to unlink 'src/Fl_win32.cxx': Invalid argument`.
- MSVC `cl.exe` compiling with debug records (`/Zi` or `/Z7`) failed with:
  `error D8050: cannot execute "...c1.dll": failed to put command line into debug record`
  (Chinese resource ID 8050 in `2052/clui.dll`).

Controlled A/B tests proved that the same unsigned helper executable behaved identically by name and
environment when moved to `%TEMP%` or `D:\<other-dir>`, and only failed when its executable path was
under the local repository directory. Therefore `build-windows.ps1` defaults `CARGO_TARGET_DIR` to
`%LOCALAPPDATA%\Weylus\cargo-target\<hash>` while staging the final application back into the
repository's `target/weylus-windows/` folder. This avoids turning off or weakening antivirus protection.
GitHub Actions does not have this local policy, so the CI job explicitly passes `-CargoTargetDir .\target`
to retain `Swatinem/rust-cache` compatibility.

If you run raw `cargo check` / `cargo test` / `cargo build` on such a host, set the same environment and
target directory manually or use the script.

## 5. Frontend toolchain coupling and Cargo build script

- `package.json` pins `typescript` to exact version `5.9.3` and `package-lock.json` locks its integrity
  hash. `tsconfig.json` sets explicit `"strict": false` and `"noEmitOnError": true` because the legacy
  1100-line `ts/lib.ts` script predates strict null/index checks (TypeScript 6.0 enables stricter defaults
  and produces 157 lines of type errors against it).
- `build.rs` runs `node node_modules/typescript/bin/tsc -p <repo>/tsconfig.json` directly. It never
  searches for global `tsc` and never runs `npm install` on its own. If `node_modules` is missing, it
  fails with an actionable instruction to run `npm ci`.
- `ts/lib.ts` has no ES imports/exports, so `tsc` emits a plain global script; `run(...)` called from
  `www/templates/index.html` is preserved. No bundler was introduced in Phase 0 to avoid breaking that
  contract.
- `build.rs` tracks `ts/lib.ts`, `tsconfig.json`, `package.json`, `package-lock.json`, and the generated
  `www/static/lib.js` (so deleting the ignored generated JS forces the build script to regenerate it
  instead of letting `include_str!` fail). The script also runs both `npm run typecheck` and
  `npm run build` explicitly before invoking Cargo. `build.rs` runs the local compiler on every
  build-script run, avoiding stale input mtime comparisons. When the emitted `lib.js` bytes are
  identical to the previous file, its old mtime is restored so Cargo/rustc incremental builds remain
  `Fresh` instead of relinking on every invocation.

The same local toolchain rule is applied to all platforms so non-Windows builds do not regress:

- GitHub Actions Windows, Linux, and macOS jobs run `npm ci` via Node 22 and do not install global TypeScript.
- Debian and Alpine Dockerfiles no longer run `npm install -g typescript`, and `docker_build.sh` runs
  `npm ci --ignore-scripts` before compiling.

## 6. Prebuilt FFmpeg details and linking

The old CI download URL
`https://www.gyan.dev/ffmpeg/builds/packages/ffmpeg-8.0.1-full_build-shared.7z` now returns HTTP 404
because Gyan removes older builds from the website's package directory. The build script instead uses
Gyan's official persistent GitHub release asset:

- URL: `https://github.com/GyanD/codexffmpeg/releases/download/8.0.1/ffmpeg-8.0.1-full_build-shared.zip`
- Size: `94,371,734` bytes
- SHA-256: `e4a40b46e3a3f3e5f2ed28352bd1fd6c733ae3808a8743682ef7f0d4e20c7d51` (cross-checked against the GitHub Releases API asset digest)

Cache locations (both ignored by `.gitignore` via `/deps/dist*`):

- ZIP archive: `deps/dist_windows_prebuilt/downloads/ffmpeg-8.0.1-full_build-shared.zip`
- Extracted SDK/DLLs: `deps/dist_windows_prebuilt/ffmpeg-8.0.1-full_build-shared/`

`build.rs` honors `WEYLUS_FFMPEG_DIR`:

- Adds `<dir>/include` to the `cc` C compile include path.
- Validates `include/libavcodec/avcodec.h` and `lib/`.
- Adds `<dir>/lib` to Cargo's native link search path when `ffmpeg-system` is enabled (legacy `INCLUDE` /
  `LIB` environment variables continue to work too).

With `ffmpeg-system` on Windows, `build.rs` skips linking `x264` directly by default: `lib/encode_video.c`
only selects `libx264` via `avcodec_find_encoder_by_name("libx264")`, and Gyan's shared FFmpeg resolves its
own codec dependencies. Source-built static FFmpeg on non-Windows still links `x264` as before. Setting
`WEYLUS_LINK_X264=1` forces the old direct `x264` link for custom shared-FFmpeg builds that require it.

This prebuilt Gyan shared package links against `msvcrt.dll` and Windows system DLLs, not separate
`VCRUNTIME140.dll` / `MSVCP140.dll` dependencies (verified via PE import inspection of `avcodec-62.dll`).

## 7. Source-built FFmpeg path and WSL bash guard

Plain `cargo build` without `ffmpeg-system` retains the historical behavior of building FFmpeg from
source into `deps/dist_<target_os>` (for example `deps/dist_windows`). Keep compatibility in mind:

1. Run `npm ci` first because `build.rs` requires the local TypeScript compiler.
2. Run from an MSVC developer environment with `cl.exe`, `lib.exe`, Windows SDK paths, GNU make/compatible
   tools, `nasm`, and a non-WSL Bash available.
3. On native MSVC (`CARGO_CFG_TARGET_ENV=msvc`), `build.rs` checks whether the resolved `bash` is
   `C:\Windows\System32\bash.exe` (WSL). If so, it fails fast with guidance instead of accidentally running
   `deps/build.sh` in WSL2 (where `OSTYPE` becomes `linux-gnu` and can trigger the MinGW cross-compile path
   or mix Linux paths with Windows `cl.exe`). Set `WEYLUS_BASH` to a suitable MSYS2/Git Bash executable
   (with required build tools installed) to override.
4. The source script skips building only if `deps/dist_<target_os>` already exists. A partial directory
   from an interrupted build is treated as present, so delete that directory before retrying.

## 8. Troubleshooting

- **`Local TypeScript compiler not found ... Run npm ci`**: run `npm ci` or let `build-windows.ps1` do it.
- **`package-lock.json` / `Cargo.lock` would need update under `--locked`**: keep the committed lockfiles;
  `Cargo.lock` is synced with package version `2026.5.22` and locked dependency resolution passes.
- **FFmpeg SHA-256 mismatch**: download was interrupted, corrupted, or upstream asset changed; the script
  removes mismatched partial downloads and redownloads. Do not bypass checksum verification blindly.
- **PowerShell script execution blocked**: invoke with
  `powershell.exe -NoProfile -ExecutionPolicy Bypass -File ...` (for the current process invocation only).
- **Missing DLL when launching**: run `target\weylus-windows\<profile>\weylus.exe` rather than copying only
  the `.exe` out of the staging directory; the DLLs must stay alongside it (or be on `PATH`).
- **Existing compiler warnings**: the community baseline emits 19 non-fatal Rust warnings
  (unused imports/fields, dead code, lifetime syntax style). They are not errors and are left untouched in
  Phase 0 to avoid source churn outside build-chain scope.
