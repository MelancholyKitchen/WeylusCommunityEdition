# Upstream `H-M-H/Weylus` PR Assessment (Pre-Phase 1/2/3)

Audit date: 2026-12-26.
Community baseline: commit `8b846c44840ed2f96ba413ea200e83760a03c466` (`feat/ai-modernize-win-ipad`,
version `2026.5.22`).
Upstream remote added: `upstream = https://github.com/H-M-H/Weylus.git`.
Upstream `master` at audit time: `38a01a8f8e429500c7e9f67fc1c88ca37a4d1e93`.

All seven PRs below were **open and unmerged** at audit time. Their commits were fetched only to
remote-tracking refs `refs/remotes/upstream-pr/<N>` for inspection. **No upstream PR code had been
cherry-picked, merged, or applied to this working tree at the Phase 0 audit time.** (Status update: after
the user's Phase 0 approval, PRs #571–#574, #581, and #582 were integrated onto this branch in later
Phase 1/2 commits; see `git log` for the recorded integration commits.)

## Methodology

1. GitHub REST API metadata (state, merged flag, base SHA, head SHA, commit/file counts) and raw PR
   diffs were collected for PRs `#571, #572, #573, #574, #581, #582, #290`.
2. Real cherry-picks (`git cherry-pick --no-commit <pr_base_sha>..<pr_head_sha>`) were tested in an
   isolated shared clone under `%TEMP%` checked out at community commit `8b846c4`. Only the PR's own
   commit range (from its GitHub `base.sha` to `head.sha`) was applied so unrelated upstream commits
   were not dragged in. Isolated clones were deleted afterwards.
3. Sequential stack cherry-picks were also tested to detect inter-PR conflicts and find clean orders.
4. Compile verification was run in a separate temporary clone containing this Phase 0 build-toolchain
   overlay (local TypeScript `5.9.3`, `WEYLUS_FFMPEG_DIR` prebuilt FFmpeg 8.0.1, MSVC `vcvars64`) using
   `cargo check --locked --features ffmpeg-system` and, for PR #581, `cargo test` (including its unit
   tests). Each scenario reset the temporary checkout and used an out-of-workspace Cargo target cache.

## Summary matrix

| PR | Title / focus | Size & commits | Standalone cherry-pick onto community | Recommended handling |
| --- | --- | --- | --- | --- |
| [#571](https://github.com/H-M-H/Weylus/pull/571) | Windows per-monitor DPI awareness + virtual-screen pen/touch coordinates | +55/-4, 1 commit (base `38a01a8f`) | Clean (exit 0) | **Direct cherry-pick** for Phase 2 |
| [#572](https://github.com/H-M-H/Weylus/pull/572) | Windows type characters without autopilot's panicking path | +152/-53, 1 commit | Clean (exit 0); also clean stacked with #571 | **Direct cherry-pick** for Phase 2 |
| [#573](https://github.com/H-M-H/Weylus/pull/573) | Keep display on while client connected; retry capture after wake | +130/-7, 1 commit | Clean (exit 0) alone; conflicts with #581 in `captrs_capture.rs` | Cherry-pick #573 first, then manually integrate #581 with semantic adjustments (Phase 1) |
| [#574](https://github.com/H-M-H/Weylus/pull/574) | 1 ms timer period and no power throttling for frame pacing (#564) | +68/-0, 1 commit | Clean (exit 0) | **Direct cherry-pick** for Phase 1 |
| [#581](https://github.com/H-M-H/Weylus/pull/581) | Non-BGRA (HDR) duplication frames, row pitch and stalled outputs | +267/-10, 1 commit (adds 4 unit tests) | Clean (exit 0) alone; conflicts with #573 in `captrs_capture.rs` | **Manual merge with #573**, review timeout semantics (Phase 1) |
| [#582](https://github.com/H-M-H/Weylus/pull/582) | Encode NVENC from system memory (NV12) instead of CUDA frames | +4/-10, 1 commit | Clean (exit 0) | Cherry-pick cleanly for Phase 1, benchmark quality/latency on target GPU |
| [#290](https://github.com/H-M-H/Weylus/pull/290) | New frontend: click-to-reconnect + accurate coordinates on HiDPI pad | +2211/-417, 4 commits, 22 files (base `e59a375d25`) | **Conflicts** in `src/protocol.rs` and `ts/lib.ts`; large cross-file rename/stack changes | **Do not cherry-pick wholesale.** Manually port selected ideas into current `ts/lib.ts` (Phase 3) |

## Per-PR technical details and caveats

### PR #571 — DPI awareness and virtual-screen pen coordinates (Phase 2)

- Files: `Cargo.toml` (adds `winapi` feature `errhandlingapi`), `src/input/autopilot_device_win.rs`,
  `src/main.rs`.
- Adds `set_dpi_awareness()` at startup before capture/input: calls `SetProcessDpiAwarenessContext` with
  `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`, falls back to v1 on older Windows, logs effective
  awareness and errors (does not abort on failure).
- Fixes the exact pen/touch coordinate bug visible in the community baseline: `ptPixelLocation` for
  `InjectSyntheticPointerInput` previously added `Geometry::VirtualScreen` `offset_x/offset_y`
  (union-relative offset) instead of absolute virtual-desktop `left/top`, unlike the mouse path.
- Overlap notes: touches `main.rs` next to where #574 inserts timing setup, and modifies the single
  `winapi` `features = [...]` line in `Cargo.toml`. Stacking #571 with #572 is clean, but stacking #571
  with #573 conflicts on `Cargo.toml`'s `winapi` feature list (both orders conflict there).

### PR #572 — Avoid Windows character-input panic (Phase 2)

- Root cause identified in the PR: autopilot's `Character` path on Windows uses `transmute_copy` from
  a smaller `KEYBDINPUT` into a larger `INPUT` union, which current Rust rejects at runtime
  (`cannot transmute_copy if Dst is larger than Src`), panicking the WebSocket handler thread and
  dropping the client.
- Extracts `map_key()` as `pub(crate)` so named keys (Enter, arrows, modifiers, F-keys) continue via
  autopilot's `keybd_event` path, while non-named characters are typed directly by `WindowsInput`:
  uses `VkKeyScanW` for layout characters and zero-initialized `INPUT` + `SendInput` with
  `KEYEVENTF_UNICODE` (proper `size_of::<INPUT>()`) for Unicode/AltGr characters, wrapping modifiers in
  correct down/up order.
- Files overlap with #571 only in `src/input/autopilot_device_win.rs` at different methods; the stack
  `571 -> 572` applies cleanly.

### PR #573 — Keep display on, wake retry, idle timeout log level (Phase 1)

- Adds `src/keep_awake.rs`: RAII `KeepAwake` guard holding
  `SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED)` on the client's
  WebSocket thread (created/dropped in `src/web.rs` around `WeylusClientHandler::run`). Drop restores
  `ES_CONTINUOUS` so host sleep behavior returns when no client is connected.
- Caveat on wake mechanism: `wake_display()` sends two relative mouse `SendInput` moves (`+1px` then
  `-1px`) to wake an already-dark display. This restores cursor position but emits mouse-move messages
  to applications, which may cause hover/selection side effects in drawing software. Consider making
  the mouse nudge optional or verifying behavior in target drawing apps during manual acceptance.
- Retries `Capturer::new` up to 16 times with 250 ms sleep (~4 s) on startup to tolerate display-wake
  transitions, and logs detailed capture errors; treats string-containing-`"Timeout"` errors as
  `debug!` instead of `warn!` (Windows only, via `err.to_string()` string matching).
- String-based `is_capture_timeout` is brittle to localized/error-text changes; when integrating with
  #581 prefer structured `captrs::CaptureError::Timeout` matching.

### PR #574 — 1 ms timer and power throttling opt-out (Phase 1)

- Single file `src/main.rs`: `timeBeginPeriod(1)` linked to `winmm`, plus
  `SetProcessInformation(ProcessPowerThrottling)` with `EXECUTION_SPEED | IGNORE_TIMER_RESOLUTION`
  (mask `0x5`), falling back to `EXECUTION_SPEED` (`0x1`) on Windows 10 where `0x4` is unsupported.
- Logs result, never aborts startup. Small cleanup candidate if porting: Windows reclaims
  `timeBeginPeriod` at process exit, and Weylus has no clean Windows shutdown hook today (`--no-gui`
  parks forever on non-Unix), so not calling `timeEndPeriod` explicitly is acceptable for process lifetime.

### PR #581 — Frame pitch, HDR scRGB conversion, and stalled-output rebuild (Phase 1)

- Files: `src/capturable/captrs_capture.rs` only, plus 4 unit tests for half-float decode, sRGB transfer,
  BGRA packing, and row-pitch handling.
- **Fixes a real memory-length bug in the community baseline**: existing code
  `transmute(self.capturer.get_stored_frame().unwrap())` transmutes `&[Bgr8]` into `&[u8]` while keeping
  the fat-pointer metadata (pixel count) unchanged, making the byte slice length **4x too short**. The
  PR explicitly constructs a byte slice with `frame.len() * size_of::<Bgr8>()`, derives real stride
  from `data.len() / height`, uses `BGR0S` for padded rows (already present in community `src/video.rs`),
  and handles `stride == width * 8` as scRGB half-float HDR via a precomputed 64 KiB LUT to sRGB8 BGRA.
- Conflicts and semantic overlaps with #573:
  1. Both modify `CaptrsRecorder` fields, `CaptrsRecorder::new`, and error mapping in the same region of
     `src/capturable/captrs_capture.rs`. Cherry-picking `581 -> 573` conflicts there.
  2. Both rewrite error formatting (`Captrs failed to capture frame: {e:?}`), and #573's simple
     `map_err` and #581's `match` on `capture_store_frame` collide textually.
  3. **Semantic timeout conflict**: #573 says idle desktop `Timeout` is normal and demotes its log to
     `debug`; #581 increments `consecutive_timeouts` on every `CaptureError::Timeout` and rebuilds the
     `Capturer` after 250 timeouts (~50 s at 200 ms timeout). For a static painting canvas with no
     screen changes, rebuilding capture every ~50 s may cause unnecessary stream hiccups or resets.
     In Phase 1 do not blindly combine both behaviors; prefer structured timeout handling, higher
     thresholds or explicit display/mode-change signals, and share a retry helper between initial
     creation and any genuine stalled-device rebuild.
- Avoids touching `lib/encode_video.c`, so it does not conflict with #582 textually.

### PR #582 — NVENC input from system memory (Phase 1)

- Removes `av_hwdevice_ctx_create(AV_HWDEVICE_TYPE_CUDA)` requirement and feeds `AV_PIX_FMT_NV12`
  system-memory frames to `h264_nvenc` with `hw_frames_ctx = NULL` instead of forcing `AV_PIX_FMT_CUDA`
  and the `HAS_LIBNPP` CUDA scaling path.
- Keeps existing NVENC `preset=p1`, `zerolatency=1`, `tune=ull` options that already exist in
  `lib/encode_video.c`. Keeps `max_b_frames=0` in `set_codec_params` (baseline already disables B-frames
  globally and sets `gop_size=12`).
- Tradeoff: avoids CUDA context/hardware-frame failures and NPP dependency, at the cost of CPU-side
  scaling to NV12 plus host-to-GPU upload instead of pure device-side frames. It does not add QSV or AMF
  encoders (those would still be separate work if needed beyond `h264_mf`). Benchmark on the user's GPU.

### PR #290 — New frontend (Phase 3 reconnect + coordinate ideas, not wholesale merge)

Commit breakdown (`e59a375d25..29d1677e`):

1. `688266c feat: support stylus pressure in macos` — an early version of what the community edition
   already merged from #289. Causes redundant `src/protocol.rs` enum/derive conflicts.
2. `0ddb4f7 fix: stylus event in windows` — improves Windows synthetic pointer flags:
   - `ENTER` -> `POINTER_FLAG_INRANGE | POINTER_FLAG_NEW`
   - `UP` -> `POINTER_FLAG_INRANGE | POINTER_FLAG_UP`
   - `CANCEL` -> `POINTER_FLAG_CANCELED | POINTER_FLAG_UP`
   - `LEAVE` -> `POINTER_FLAG_NONE` (clears `INRANGE`)
   - Touch map and mouse handler handle `ENTER`/`LEAVE` without bogus touch/mouse transitions.
   Note: this 2024 commit predates community `OVER`/`OUT` handling; if porting, preserve community's
   `OVER`/`OUT` behavior deliberately rather than regressing match arms (also note community currently
   still has `PointerType::Unknown => todo!()` in `autopilot_device_win.rs`).
3. `0145783 feat: new frontend part` — renames `ts/lib.ts` -> `www/src/index.ts` (80% similarity) and
   `tsconfig.json` -> `www/tsconfig.json`, adds Preact/Signals/Sass/esbuild stack under `www/` using
   pnpm or npm with caret dependencies, modifies `Cargo.toml`/`Cargo.lock`/Docker/CI, and rewrites
   `build.rs` to run `pnpm install` or `npm install` and frontend bundling inside Cargo's build script.
4. `29d1677 chore: remove package-lock.json` — removes the npm lockfile that `0145783` added, leaving
   non-reproducible npm fallback installs.

Observed cherry-pick conflicts when applying all 4 commits onto community:

- `src/protocol.rs` (`UU`, stages 1/2/3): community has `Rect`, `CustomInputAreas`, and `OVER`/`OUT` arms
  plus its own derive set; the duplicate macOS pressure commit re-adds conflicting enum blocks. Most of
  the protocol changes already exist in community (`PointerType` already has `PartialEq, Eq` and
  `PointerEventType` already has `ENTER`, `LEAVE`, `OVER`, `OUT`).
- `ts/lib.ts` (`UU`, stages 1/2/3): Git's rename detection pairs community's heavily evolved
  `ts/lib.ts` (custom input areas, min pressure, coalesced events, current settings UI) with renamed
  `www/src/index.ts`, producing overlapping edit conflicts across the file.
- Build conflict by design: #290's `build.rs` runs network package installation (`pnpm install` /
  `npm install`) during Cargo builds and uses `www/` paths with `^` dependency ranges. That directly
  contradicts Phase 0's locked `package.json`/`package-lock.json`, `npm ci`, local `tsc`, and offline
  Cargo build rules.

Recommended ports from #290 into current architecture (Phase 3, and Phase 2 as noted):

- **Connection state machine** (concept from `makeConnection` in #290's `index.ts`):
  - Store current `WebSocket` in a shared mutable slot rather than permanently capturing it inside
    `Settings` / `PointerHandler` constructors (`this.webSocket` in current code would otherwise keep
    sending on a closed socket after reconnect).
  - Guard all callbacks with stale-socket identity checks (`if (currentSocket !== ws) return`) and a
    `disconnected` latch so `onerror` + `onclose` don't schedule duplicate reconnects.
  - Show non-blocking connecting/disconnected banners with a click button to reconnect immediately
    (no full PWA reload), plus bounded exponential-backoff auto-reconnect and immediate retry on
    `visibilitychange` / `online` events. On reconnect, resend `GetCapturableList`, server `Config`, and
    `PauseVideo`/`ResumeVideo` according to state; rebuild/reset MSE `SourceBuffer` and pending queue
    cleanly on `NewVideo` so stale MP4 fragments from the previous connection are never appended.
- **Pointer hygiene**:
  - Set pointer capture on `pointerdown` (`setPointerCapture`) with matching release/cancel handling,
    plus `preventDefault()` and `touch-action: none` so iPad Pencil strokes do not scroll/zoom the page.
  - Cache `targetRect` and refresh on `pointerdown`/layout changes (`resize`, `orientationchange`,
    fullscreen/scroll) instead of calling `getBoundingClientRect()` on every coalesced sample; verify
    it does not become stale when the video aspect ratio or container CSS changes.
  - Keep `getCoalescedEvents()` batching already present in community.
  - Evaluate `precise-client-coord` / `estimateCoord` smoothing **cautiously**: smoothing can reduce
    jitter on cheap touch digitizers but may add lag or alter fast curves on Apple Pencil. Do not enable
    opaque smoothing by default for a professional pen tablet without iPad A/B testing; prefer direct
    coalesced samples plus proper pressure mapping in Phase 2.

## Cherry-pick conflict and compile test results

### Standalone cherry-pick conflict summary

- Clean cherry-picks (exit 0, no conflict markers): **#571, #572, #573, #574, #581, #582**.
- Dirty cherry-pick: **#290** (conflicts in `src/protocol.rs` and `ts/lib.ts` as explained above).
- Pure `git apply --3way` of squash patches exited 1 even for the clean cherry-pickable PRs because raw
  `git diff` lacks full blob index context without a temporary index; real `git cherry-pick` using Git
 's commit/merge machinery is the accurate test and is the recommended mechanism.

### Sequential stack cherry-pick summary

- Phase 2 stack `571 -> 572`: cherry-pick clean (no textual conflicts).
- Phase 1 order `582 -> 581 -> 573 -> 574`: **conflicts at PR #573** in
  `src/capturable/captrs_capture.rs` (because #581 rewrote `CaptrsRecorder` first).

### `cargo check` / `cargo test` results on Phase 0 overlay (isolated clone)

All compile scenarios below ran against Phase 0's prebuilt FFmpeg `8.0.1` MSVC path, local TypeScript
`5.9.3`, and `CARGO_TARGET_DIR` outside the workspace:

| Scenario | PRs applied in order | Cherry-pick result | `cargo check` / `cargo test` (`--locked --features ffmpeg-system`) |
| --- | --- | --- | --- |
| `pr571` | `571` | Clean | `cargo check` exit **0** |
| `pr572` | `572` | Clean | `cargo check` exit **0** |
| `pr573` | `573` | Clean | `cargo check` exit **0** |
| `pr574` | `574` | Clean | `cargo check` exit **0** |
| `pr581_test` | `581` | Clean | `cargo test` exit **0**, **4 tests passed** (the PR's HDR/LUT/pitch unit tests), 0 failed |
| `pr582` | `582` | Clean | `cargo check` exit **0** |
| `phase2_571_572` | `571 -> 572` | Clean | `cargo check` exit **0** |
| `phase1_573_574_582` | `573 -> 574 -> 582` | Clean | `cargo check` exit **0** |
| `cross_571_573_574_572` | `571 -> 573` (stopped at conflict) | Conflict at **#573** in `Cargo.toml` (`winapi` features line) | Not compiled (cherry-pick conflict); union `"errhandlingapi", "winbase", "winnt"` on that line to resolve (also add `"winuser"` explicitly to avoid relying on transitive feature unification) |

Additional explicit reverse-order test `573 -> 571` also conflicts in the exact same `Cargo.toml`
`winapi` feature list line, confirming the conflict is symmetric and limited to that one dependency
array. Baseline Rust warnings remain non-fatal warnings; no new compile errors were introduced by any
of the cleanly applied PRs.

## Integration checklist before touching main branch for Phase 1 / Phase 2

1. Confirm user approval of the per-PR strategy above before any cherry-pick into
   `feat/ai-modernize-win-ipad`.
2. Keep Phase 0's local `package.json` / `build.rs` toolchain authoritative; never accept #290's
   `build.rs` auto-install logic.
3. Do Phase 1 PR integration in small commits (`#574`, `#573`, manual `#581`+`#573` merge, `#582`
   benchmarked separately) with `cargo check --locked --features ffmpeg-system` and tests after each
   logical commit so a failure is attributable.
4. Do Phase 2 PR integration (`#571`, `#572`) with `cargo check` and unit tests, then run iPad + Windows
   manual verification (Per-Monitor V2 effective log, negative-coordinate monitor placement, mixed
   100%/150%/200% DPI scaling, pressure/tilt, `Ctrl+Z`, `Ctrl+Shift+Z`, AltGr characters, no dropped
   connection on key input).
