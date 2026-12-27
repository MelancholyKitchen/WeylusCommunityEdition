use std::os::raw::{c_int, c_uchar, c_void};
use std::time::Instant;

use tracing::warn;

use crate::cerror::CError;

extern "C" {
    fn init_video_encoder(
        rust_ctx: *mut c_void,
        width_in: c_int,
        height_in: c_int,
        width_out: c_int,
        height_out: c_int,
        try_vaapi: c_int,
        try_nvenc: c_int,
        try_videotoolbox: c_int,
        try_mediafoundation: c_int,
        try_qsv: c_int,
        try_amf: c_int,
        bitrate_kbps: c_int,
        codec_family: c_int,
    ) -> *mut c_void;
    fn open_video(handle: *mut c_void, err: *mut CError);
    fn destroy_video_encoder(handle: *mut c_void);
    fn encode_video_frame(handle: *mut c_void, micros: c_int, err: *mut CError);

    fn fill_rgb(ctx: *mut c_void, data: *const u8, err: *mut CError);
    fn fill_rgb0(ctx: *mut c_void, data: *const u8, err: *mut CError);
    fn fill_bgr0(ctx: *mut c_void, data: *const u8, stride: c_int, err: *mut CError);
}

// this is used as callback in lib/encode_video.c via ffmpegs AVIOContext
#[no_mangle]
fn write_video_packet(video_encoder: *mut c_void, buf: *const c_uchar, buf_size: c_int) -> c_int {
    let video_encoder = unsafe { (video_encoder as *mut VideoEncoder).as_mut().unwrap() };
    (video_encoder.write_data)(unsafe {
        std::slice::from_raw_parts(buf as *const u8, buf_size as usize)
    });
    0
}

pub enum PixelProvider<'a> {
    // 8 bits per color
    RGB(usize, usize, &'a [u8]),
    RGB0(usize, usize, &'a [u8]),
    BGR0(usize, usize, &'a [u8]),
    // width, height, stride
    BGR0S(usize, usize, usize, &'a [u8]),
}

impl<'a> PixelProvider<'a> {
    pub fn size(&self) -> (usize, usize) {
        match self {
            PixelProvider::RGB(w, h, _) => (*w, *h),
            PixelProvider::RGB0(w, h, _) => (*w, *h),
            PixelProvider::BGR0(w, h, _) => (*w, *h),
            PixelProvider::BGR0S(w, h, _, _) => (*w, *h),
        }
    }
}

#[derive(Clone, Copy)]
pub struct EncoderOptions {
    pub try_vaapi: bool,
    pub try_nvenc: bool,
    pub try_videotoolbox: bool,
    pub try_mediafoundation: bool,
    pub try_qsv: bool,
    pub try_amf: bool,
}

pub struct VideoEncoder {
    handle: *mut c_void,
    width_in: usize,
    height_in: usize,
    width_out: usize,
    height_out: usize,
    write_data: Box<dyn FnMut(&[u8])>,
    start_time: Instant,
}

impl VideoEncoder {
    pub fn new(
        width_in: usize,
        height_in: usize,
        width_out: usize,
        height_out: usize,
        mut write_data: impl FnMut(&[u8]) + 'static,
        options: EncoderOptions,
        bitrate_kbps: u32,
        codec_family: u32,
    ) -> Result<Box<Self>, CError> {
        let mut video_encoder = Box::new(Self {
            handle: std::ptr::null_mut(),
            width_in,
            height_in,
            width_out,
            height_out,
            write_data: Box::new(move |data| write_data(data)),
            start_time: Instant::now(),
        });
        let handle = unsafe {
            init_video_encoder(
                video_encoder.as_mut() as *mut _ as *mut c_void,
                width_in as c_int,
                height_in as c_int,
                width_out as c_int,
                height_out as c_int,
                options.try_vaapi.into(),
                options.try_nvenc.into(),
                options.try_videotoolbox.into(),
                options.try_mediafoundation.into(),
                options.try_qsv.into(),
                options.try_amf.into(),
                bitrate_kbps as c_int,
                codec_family as c_int,
            )
        };
        video_encoder.handle = handle;

        let mut err = CError::new();
        unsafe { open_video(video_encoder.handle, &mut err) };
        if err.is_err() {
            return Err(err);
        }
        Ok(video_encoder)
    }

    pub fn encode(&mut self, pixel_provider: PixelProvider) {
        let mut err = CError::new();
        match pixel_provider {
            PixelProvider::BGR0(w, _, bgr0) => unsafe {
                fill_bgr0(self.handle, bgr0.as_ptr(), (w * 4) as c_int, &mut err);
            },
            PixelProvider::BGR0S(_, _, stride, bgr0) => unsafe {
                fill_bgr0(self.handle, bgr0.as_ptr(), stride as c_int, &mut err);
            },
            PixelProvider::RGB(_, _, rgb) => unsafe {
                fill_rgb(self.handle, rgb.as_ptr(), &mut err);
            },
            PixelProvider::RGB0(_, _, rgb) => unsafe {
                fill_rgb0(self.handle, rgb.as_ptr(), &mut err);
            },
        }
        if err.is_err() {
            warn!("Failed to fill video frame: {}", err);
            return;
        }
        unsafe {
            encode_video_frame(
                self.handle,
                (Instant::now() - self.start_time).as_millis() as c_int,
                &mut err,
            );
        }
        if err.is_err() {
            warn!("Failed to encode video frame: {}", err);
            return;
        }
    }

    pub fn check_size(
        &self,
        width_in: usize,
        height_in: usize,
        width_out: usize,
        height_out: usize,
    ) -> bool {
        (self.width_in == width_in)
            && (self.height_in == height_in)
            && (self.width_out == width_out)
            && (self.height_out == height_out)
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { destroy_video_encoder(self.handle) }
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn software_opts() -> EncoderOptions {
        EncoderOptions {
            try_vaapi: false,
            try_nvenc: false,
            try_videotoolbox: false,
            try_mediafoundation: false,
            try_qsv: false,
            try_amf: false,
        }
    }

    fn run_synthetic_stream(opts: EncoderOptions, bitrate_kbps: u32, codec_family: u32) -> Vec<u8> {
        let output = Arc::new(Mutex::new(Vec::new()));
        let out_clone = output.clone();
        let mut encoder = VideoEncoder::new(320, 180, 320, 180, move |data| {
            out_clone.lock().unwrap().extend_from_slice(data);
        }, opts, bitrate_kbps, codec_family)
        .expect("video encoder should open");
        for frame_idx in 0..8u32 {
            let mut bgra = vec![0u8; 320 * 180 * 4];
            for (i, px) in bgra.chunks_exact_mut(4).enumerate() {
                let x = (i % 320) as u32;
                let y = (i / 320) as u32;
                px[0] = ((x + frame_idx * 7) & 0xff) as u8;
                px[1] = ((y * 2 + frame_idx * 3) & 0xff) as u8;
                px[2] = 180;
                px[3] = 255;
            }
            std::thread::sleep(Duration::from_millis(16));
            encoder.encode(PixelProvider::BGR0(320, 180, &bgra));
        }
        drop(encoder);
        Arc::try_unwrap(output).unwrap().into_inner().unwrap()
    }

    fn assert_has(data: &[u8], tag: &[u8; 4], what: &str) {
        assert!(data.len() > 400, "stream unexpectedly small ({what}): {}", data.len());
        assert!(data.windows(4).any(|w| w == b"ftyp"), "missing MP4 ftyp ({what})");
        assert!(data.windows(4).any(|w| w == tag), "missing MP4 codec box/tag {what}");
    }

    #[test]
    fn software_encoder_emits_fragmented_mp4() {
        let data = run_synthetic_stream(software_opts(), 0, 0);
        assert_has(&data, b"avcC", "H.264 avcC");
    }

    #[test]
    fn software_bitrate_target_mode_emits_mp4() {
        let data = run_synthetic_stream(software_opts(), 6000, 0);
        assert_has(&data, b"avcC", "H.264 ABR avcC");
    }

    #[test]
    fn software_hevc_emits_hvc1_fmp4() {
        let data = run_synthetic_stream(software_opts(), 0, 1);
        assert_has(&data, b"hvc1", "HEVC hvc1 sample entry");
        assert!(data.windows(4).any(|w| w == b"hvcC"), "missing hvcC config box");
    }

    #[test]
    fn software_vp9_emits_fmp4() {
        let data = run_synthetic_stream(software_opts(), 0, 2);
        assert!(data.windows(4).any(|w| w == b"ftyp"), "missing VP9 ftyp");
        assert!(
            data.windows(4).any(|w| w == b"vp09") || data.windows(4).any(|w| w == b"vpcC"),
            "missing VP9 mp4 boxes"
        );
    }

    #[test]
    fn software_av1_emits_fmp4() {
        let data = run_synthetic_stream(software_opts(), 0, 3);
        assert!(data.windows(4).any(|w| w == b"ftyp"), "missing AV1 ftyp");
        assert!(
            data.windows(4).any(|w| w == b"av01") || data.windows(4).any(|w| w == b"av1C"),
            "missing AV1 mp4 boxes"
        );
    }

    #[test]
    fn nvenc_baseline_or_fallback_emits_baseline_sps() {
        let mut opts = software_opts();
        opts.try_nvenc = true;
        let data = run_synthetic_stream(opts, 6000, 0);
        assert_has(&data, b"avcC", "NVENC Baseline avcC");
        let pos = data.windows(4).position(|w| w == b"avcC").unwrap();
        let profile_idc = data[pos + 5];
        assert_eq!(profile_idc, 0x42, "expected Baseline profile_idc 0x42, got {profile_idc:#x}");
        assert!(!data.windows(4).any(|w| w == b"x264"), "NVENC test fell back to software x264");
    }

    #[test]
    fn nvenc_hevc_family_emits_hvc1_fmp4() {
        let mut opts = software_opts();
        opts.try_nvenc = true;
        let data = run_synthetic_stream(opts, 8000, 1);
        assert_has(&data, b"hvc1", "NVENC HEVC hvc1");
        assert!(!data.windows(4).any(|w| w == b"x265"), "NVENC HEVC test fell back to software x265");
    }

    #[test]
    fn qsv_amf_unavailable_falls_back_safely() {
        let mut opts = software_opts();
        opts.try_qsv = true;
        opts.try_amf = true;
        let data = run_synthetic_stream(opts, 0, 0);
        assert_has(&data, b"avcC", "QSV/AMF fallback avcC");
    }

    #[test]
    fn mediafoundation_or_fallback_emits_fragmented_mp4() {
        let mut opts = software_opts();
        opts.try_mediafoundation = true;
        let data = run_synthetic_stream(opts, 0, 0);
        assert_has(&data, b"avcC", "MediaFoundation avcC");
    }
}
