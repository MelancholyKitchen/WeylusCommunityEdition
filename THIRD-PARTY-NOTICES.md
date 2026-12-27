# Third-Party Notices

This project is derived from [H-M-H/Weylus](https://github.com/H-M-H/Weylus) and
[electronstudio/WeylusCommunityEdition](https://github.com/electronstudio/WeylusCommunityEdition).
Weylus is licensed under the **GNU Affero General Public License, version 3 or later (AGPL-3.0-or-later)**;
contributed work identified in [`CONTRIBUTORS`](./CONTRIBUTORS) is licensed under the 3-Clause BSD License.
See [`LICENSE`](./LICENSE) for the full terms.

## FFmpeg prebuilt shared libraries (bundled in Windows binary packages)

The Windows release archives bundle FFmpeg 8.0.1 shared libraries (`avcodec`, `avdevice`, `avfilter`,
`avformat`, `avutil`, `swresample`, `swscale`) from the prebuilt package:

- **Package name**: `ffmpeg-8.0.1-full_build-shared`
- **Version**: `8.0.1`
- **Prebuilt download URL**: https://github.com/GyanD/codexffmpeg/releases/download/8.0.1/ffmpeg-8.0.1-full_build-shared.zip
- **Verified SHA-256 of the zip archive**:
  `e4a40b46e3a3f3e5f2ed28352bd1fd6c733ae3808a8743682ef7f0d4e20c7d51`
- **Prebuilt maintainer**: Gyan Doshi (`GyanD/codexffmpeg`)
- **Upstream project and corresponding source**: FFmpeg `8.0.1`
  - Official project: https://ffmpeg.org/
  - Official source archive for FFmpeg 8.0.1: https://ffmpeg.org/releases/ffmpeg-8.0.1.tar.xz
  - Build script / configuration of the `full_build` flavor is published by `GyanD/codexffmpeg`
    (see the release page above and its repository build scripts).

### License note for FFmpeg

The `full_build` flavor of FFmpeg includes GPL-enabled components (such as `libx264` / `libx265`).
Because those components are included, the combined FFmpeg build is licensed under **GPL-3.0-or-later**.
FFmpeg's own license text is included in every release archive as **`FFmpeg-LICENSE.txt`**.

## Other open-source dependencies

- The desktop control panel (`desktop-control/`) is built with **Tauri 2** (MIT or Apache-2.0) and Rust crates
  (predominantly MIT / Apache-2.0 / BSD licenses). You can audit exact crate licenses in `Cargo.lock` via `cargo about` or `cargo deny`.
- Original Weylus dependencies (Rust, TypeScript, FLTK, etc.) retain their respective upstream licenses.
