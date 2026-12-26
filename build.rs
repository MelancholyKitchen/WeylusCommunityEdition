use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_on_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn canonical_or_self(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn is_wsl_bash(path: &Path) -> bool {
    let resolved = canonical_or_self(path);
    if let Some(system_root) = env::var_os("SystemRoot") {
        let system_bash =
            canonical_or_self(&PathBuf::from(system_root).join("System32").join("bash.exe"));
        if resolved
            .to_string_lossy()
            .eq_ignore_ascii_case(&system_bash.to_string_lossy())
        {
            return true;
        }
    }

    resolved
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase()
        .ends_with("\\windows\\system32\\bash.exe")
}

fn bash_for_source_build(target_os: &str, target_env: &str) -> OsString {
    println!("cargo:rerun-if-env-changed=WEYLUS_BASH");
    if let Some(custom) = env::var_os("WEYLUS_BASH") {
        if custom.is_empty() {
            panic!("WEYLUS_BASH is set but empty; unset it or point it to an MSYS2/Git Bash executable.");
        }
        return custom;
    }

    if target_os == "windows" && target_env == "msvc" {
        if let Some(found) = find_on_path(&["bash.exe", "bash"]) {
            if is_wsl_bash(&found) {
                panic!(
                    "Native MSVC source-FFmpeg builds cannot use WSL bash (found {}). \
                     Run `scripts/build-windows.ps1` for the reproducible prebuilt-FFmpeg path, \
                     or set WEYLUS_BASH to an MSYS2/Git Bash executable with make and nasm installed.",
                    found.display()
                );
            }
        }
    }

    OsString::from("bash")
}

fn build_ffmpeg(dist_dir: &Path, enable_libnpp: bool, manifest_dir: &Path, target_env: &str) {
    if dist_dir.exists() {
        return;
    }

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let bash = bash_for_source_build(&target_os, target_env);
    let deps_dir = manifest_dir.join("deps");
    let clean_status = Command::new(&bash)
        .arg("clean.sh")
        .current_dir(&deps_dir)
        .status()
        .expect("Failed to clean ffmpeg build!");
    if !clean_status.success() {
        panic!("Failed to clean ffmpeg sources: {clean_status}");
    }

    let build_status = Command::new(&bash)
        .arg("build.sh")
        .current_dir(&deps_dir)
        .env("DIST", dist_dir)
        .env("ENABLE_LIBNPP", if enable_libnpp { "y" } else { "n" })
        .status()
        .expect("Failed to run bash for ffmpeg build!");
    if !build_status.success() {
        panic!("Failed to build ffmpeg: {build_status}");
    }
}

fn run_local_tsc(manifest_dir: &Path) {
    for tracked in [
        "ts/lib.ts",
        "tsconfig.json",
        "package.json",
        "package-lock.json",
        "www/static/lib.js",
    ] {
        println!("cargo:rerun-if-changed={tracked}");
    }
    println!("cargo:rerun-if-env-changed=NODE");

    let tsc_path = manifest_dir.join("node_modules/typescript/bin/tsc");
    if !tsc_path.is_file() {
        panic!(
            "Local TypeScript compiler not found at {}. Run `npm ci` before building Weylus.",
            tsc_path.display()
        );
    }

    let lib_js_path = manifest_dir.join("www/static/lib.js");
    let previous_output = fs::read(&lib_js_path).ok().and_then(|bytes| {
        fs::metadata(&lib_js_path)
            .and_then(|m| m.modified())
            .ok()
            .map(|mtime| (bytes, mtime))
    });

    let node = env::var_os("NODE").unwrap_or_else(|| OsString::from("node"));
    let status = Command::new(&node)
        .arg(&tsc_path)
        .arg("-p")
        .arg(manifest_dir.join("tsconfig.json"))
        .current_dir(manifest_dir)
        .status()
        .unwrap_or_else(|err| {
            panic!(
                "Failed to launch Node.js ({}) to run local TypeScript: {err}. \
                 Install Node.js >= 18 or set NODE to node.exe.",
                PathBuf::from(&node).display()
            )
        });
    if !status.success() {
        panic!("Local TypeScript compilation failed with status {status}.");
    }

    // Preserve lib.js mtime when emitted bytes did not change so Cargo/rustc stay Fresh.
    if let Some((old_bytes, old_mtime)) = previous_output {
        if fs::read(&lib_js_path)
            .map(|b| b == old_bytes)
            .unwrap_or(false)
        {
            if let Ok(file) = fs::OpenOptions::new().write(true).open(&lib_js_path) {
                let times = fs::FileTimes::new().set_modified(old_mtime);
                let _ = file.set_times(times);
            }
        }
    }
}

fn main() {
    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set by Cargo"),
    );
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    let deps_dir = manifest_dir
        .join("deps")
        .canonicalize()
        .expect("Failed to canonicalize deps directory");
    let dist_dir = deps_dir.join(format!("dist_{}", target_os));

    println!("cargo:rerun-if-env-changed=I_AM_BUILDING_THIS_AT_HOME_AND_WANT_LIBNPP");
    let enable_libnpp = env::var("I_AM_BUILDING_THIS_AT_HOME_AND_WANT_LIBNPP")
        .map(|v| ["y", "yes", "true", "1"].contains(&v.to_lowercase().as_str()))
        .unwrap_or(false);
    let is_ffmpeg_system = env::var("CARGO_FEATURE_FFMPEG_SYSTEM").is_ok();

    if !is_ffmpeg_system {
        build_ffmpeg(&dist_dir, enable_libnpp, &manifest_dir, &target_env);
    }

    run_local_tsc(&manifest_dir);

    println!("cargo:rerun-if-env-changed=WEYLUS_FFMPEG_DIR");
    let ffmpeg_dir = env::var_os("WEYLUS_FFMPEG_DIR").map(PathBuf::from);
    if let Some(dir) = &ffmpeg_dir {
        let include_dir = dir.join("include");
        let lib_dir = dir.join("lib");
        if !include_dir.join("libavcodec/avcodec.h").is_file() || !lib_dir.is_dir() {
            panic!(
                "WEYLUS_FFMPEG_DIR={} is invalid: expected include/libavcodec/avcodec.h and lib/.",
                dir.display()
            );
        }
    }

    println!("cargo:rerun-if-changed=lib/encode_video.c");
    let mut cc_video = cc::Build::new();
    cc_video.file(manifest_dir.join("lib/encode_video.c"));
    if let Some(dir) = &ffmpeg_dir {
        cc_video.include(dir.join("include"));
    } else {
        cc_video.include(dist_dir.join("include"));
    }
    if ["linux", "windows"].contains(&target_os.as_str()) {
        cc_video.define("HAS_NVENC", None);
    }
    if target_os == "linux" {
        cc_video.define("HAS_VAAPI", None);
    }
    if target_os == "macos" {
        cc_video.define("HAS_VIDEOTOOLBOX", None);
    }
    if target_os == "windows" {
        cc_video.define("HAS_MEDIAFOUNDATION", None);
    }
    if enable_libnpp {
        cc_video.define("HAS_LIBNPP", None);
    }
    cc_video.compile("video");

    println!("cargo:rerun-if-changed=lib/error.h");
    println!("cargo:rerun-if-changed=lib/error.c");
    cc::Build::new()
        .file(manifest_dir.join("lib/error.c"))
        .compile("error");
    println!("cargo:rerun-if-changed=lib/log.h");
    println!("cargo:rerun-if-changed=lib/log.c");
    cc::Build::new()
        .file(manifest_dir.join("lib/log.c"))
        .compile("log");

    let ffmpeg_link_kind =
        // https://github.com/rust-lang/rust/pull/72785
        // https://users.rust-lang.org/t/linking-on-windows-without-wholearchive/49846/3
        if cfg!(target_os = "windows") || is_ffmpeg_system {
            "dylib"
        } else {
            "static"
        };
    println!("cargo:rustc-link-lib={}=avdevice", ffmpeg_link_kind);
    println!("cargo:rustc-link-lib={}=avformat", ffmpeg_link_kind);
    println!("cargo:rustc-link-lib={}=avfilter", ffmpeg_link_kind);
    println!("cargo:rustc-link-lib={}=avcodec", ffmpeg_link_kind);
    println!("cargo:rustc-link-lib={}=swresample", ffmpeg_link_kind);
    println!("cargo:rustc-link-lib={}=swscale", ffmpeg_link_kind);
    println!("cargo:rustc-link-lib={}=avutil", ffmpeg_link_kind);

    // encode_video.c only selects libx264 through avcodec_find_encoder_by_name().
    // Static FFmpeg still needs libx264 at final link time, while the Windows
    // prebuilt shared FFmpeg resolves its own codec dependencies.
    println!("cargo:rerun-if-env-changed=WEYLUS_LINK_X264");
    let force_x264 = env::var("WEYLUS_LINK_X264")
        .map(|v| ["y", "yes", "true", "1"].contains(&v.to_ascii_lowercase().as_str()))
        .unwrap_or(false);
    if !is_ffmpeg_system || target_os != "windows" || force_x264 {
        println!("cargo:rustc-link-lib={}=x264", ffmpeg_link_kind);
    }

    if enable_libnpp {
        if let Ok(lib_paths) = env::var("LIBRARY_PATH") {
            for lib_path in lib_paths.split(':') {
                println!("cargo:rustc-link-search={}", lib_path);
            }
        }
        println!("cargo:rustc-link-lib=dylib=nppig");
        println!("cargo:rustc-link-lib=dylib=nppicc");
        println!("cargo:rustc-link-lib=dylib=nppc");
        println!("cargo:rustc-link-lib=dylib=nppidei");
        println!("cargo:rustc-link-lib=dylib=nppif");
    }
    if !is_ffmpeg_system {
        println!(
            "cargo:rustc-link-search={}",
            dist_dir.join("lib").to_string_lossy()
        );
    } else if let Some(dir) = &ffmpeg_dir {
        println!(
            "cargo:rustc-link-search=native={}",
            dir.join("lib").to_string_lossy()
        );
    }

    if target_os == "linux" {
        linux(&manifest_dir);
    }

    if target_os == "macos" {
        println!("cargo:rustc-link-lib=framework=VideoToolbox");
        println!("cargo:rustc-link-lib=framework=CoreMedia");
    }

    if target_os == "windows" {
        println!("cargo:rustc-link-lib=dylib=mfplat");
        println!("cargo:rustc-link-lib=dylib=mfuuid");
        println!("cargo:rustc-link-lib=dylib=ole32");
        println!("cargo:rustc-link-lib=dylib=strmiids");
        println!("cargo:rustc-link-lib=dylib=vfw32");
        println!("cargo:rustc-link-lib=dylib=shlwapi");
        println!("cargo:rustc-link-lib=dylib=bcrypt");
    }
}

fn linux(manifest_dir: &Path) {
    println!("cargo:rerun-if-changed=lib/linux/uinput.c");
    println!("cargo:rerun-if-changed=lib/linux/xcapture.c");
    println!("cargo:rerun-if-changed=lib/linux/xhelper.c");
    println!("cargo:rerun-if-changed=lib/linux/xhelper.h");

    cc::Build::new()
        .file(manifest_dir.join("lib/linux/uinput.c"))
        .file(manifest_dir.join("lib/linux/xcapture.c"))
        .file(manifest_dir.join("lib/linux/xhelper.c"))
        .compile("linux");

    println!("cargo:rustc-link-lib=X11");
    println!("cargo:rustc-link-lib=Xext");
    println!("cargo:rustc-link-lib=Xrandr");
    println!("cargo:rustc-link-lib=Xfixes");
    println!("cargo:rustc-link-lib=Xcomposite");
    println!("cargo:rustc-link-lib=Xi");
    let va_link_kind = if env::var("CARGO_FEATURE_VA_STATIC").is_ok() {
        "static"
    } else {
        "dylib"
    };
    println!("cargo:rustc-link-lib={}=va", va_link_kind);
    println!("cargo:rustc-link-lib={}=va-drm", va_link_kind);
    println!("cargo:rustc-link-lib={}=va-x11", va_link_kind);
    println!("cargo:rustc-link-lib=drm");
    println!("cargo:rustc-link-lib=xcb-dri3");
    println!("cargo:rustc-link-lib=X11-xcb");
    println!("cargo:rustc-link-lib=xcb");
}
