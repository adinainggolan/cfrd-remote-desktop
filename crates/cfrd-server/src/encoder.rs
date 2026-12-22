use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use cfrd_protocol::{DirtyTile, FrameEncoding, ServerMessage, StreamSettings, VideoCodec};
use jpeg_encoder::{ColorType, Encoder as JpegEncoder};
use openh264::encoder::{Encoder as H264Encoder, EncoderConfig, FrameType, RateControlMode, SpsPpsStrategy, UsageType};
use openh264::formats::YUVSlices;
use openh264::{OpenH264API, Timestamp};
use tracing::{debug, info};

const TILE_SIZE: u32 = 128;

/// Planar YUV 4:2:0 (`I420`) raw frame shared across all display backends and per-client encoders.
#[derive(Debug, Clone)]
pub struct RawI420Frame {
    pub frame_id: u64,
    pub width: u32,
    pub height: u32,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
}

impl RawI420Frame {
    /// Construct from a contiguous planar I420 buffer (`Y` + `U` + `V`, total `w * h * 3 / 2` bytes).
    pub fn from_planar_i420(frame_id: u64, width: u32, height: u32, planar: &[u8]) -> Result<Self> {
        let w = (width & !1).max(2);
        let h = (height & !1).max(2);
        let y_len = (w * h) as usize;
        let uv_len = ((w / 2) * (h / 2)) as usize;
        let expected = y_len + uv_len * 2;
        if planar.len() < expected {
            anyhow::bail!(
                "I420 buffer too small: got {}, expected {} for {}x{}",
                planar.len(),
                expected,
                w,
                h
            );
        }
        Ok(Self {
            frame_id,
            width: w,
            height: h,
            y: planar[..y_len].to_vec(),
            u: planar[y_len..y_len + uv_len].to_vec(),
            v: planar[y_len + uv_len..expected].to_vec(),
        })
    }

    /// Fast BT.601 integer RGB24 -> planar I420 conversion.
    pub fn from_rgb24(frame_id: u64, width: u32, height: u32, rgb: &[u8]) -> Self {
        let w = (width & !1).max(2) as usize;
        let h = (height & !1).max(2) as usize;
        let stride = width as usize * 3;
        let mut y_plane = vec![0u8; w * h];
        let mut u_plane = vec![128u8; (w / 2) * (h / 2)];
        let mut v_plane = vec![128u8; (w / 2) * (h / 2)];

        for row in (0..h).step_by(2) {
            let r0 = row * stride;
            let r1 = (row + 1) * stride;
            let y0_off = row * w;
            let y1_off = (row + 1) * w;
            let uv_off = (row / 2) * (w / 2);

            for col in (0..w).step_by(2) {
                let c0 = r0 + col * 3;
                let c1 = c0 + 3;
                let c2 = r1 + col * 3;
                let c3 = c2 + 3;

                let (r00, g00, b00) = (rgb[c0] as i32, rgb[c0 + 1] as i32, rgb[c0 + 2] as i32);
                let (r01, g01, b01) = (rgb[c1] as i32, rgb[c1 + 1] as i32, rgb[c1 + 2] as i32);
                let (r10, g10, b10) = (rgb[c2] as i32, rgb[c2 + 1] as i32, rgb[c2 + 2] as i32);
                let (r11, g11, b11) = (rgb[c3] as i32, rgb[c3 + 1] as i32, rgb[c3 + 2] as i32);

                y_plane[y0_off + col] = rgb_to_y(r00, g00, b00);
                y_plane[y0_off + col + 1] = rgb_to_y(r01, g01, b01);
                y_plane[y1_off + col] = rgb_to_y(r10, g10, b10);
                y_plane[y1_off + col + 1] = rgb_to_y(r11, g11, b11);

                let ra = (r00 + r01 + r10 + r11) >> 2;
                let ga = (g00 + g01 + g10 + g11) >> 2;
                let ba = (b00 + b01 + b10 + b11) >> 2;
                u_plane[uv_off + col / 2] = rgb_to_u(ra, ga, ba);
                v_plane[uv_off + col / 2] = rgb_to_v(ra, ga, ba);
            }
        }

        Self {
            frame_id,
            width: w as u32,
            height: h as u32,
            y: y_plane,
            u: u_plane,
            v: v_plane,
        }
    }

    /// Fast BT.601 integer BGRA/BGRX -> planar I420 conversion (used by X11 & Windows backends).
    #[allow(dead_code)]
    pub fn from_bgra(frame_id: u64, width: u32, height: u32, bgra: &[u8]) -> Self {
        Self::from_bgra_strided(frame_id, width, height, width as usize * 4, bgra)
    }

    /// Fast BT.601 integer BGRA/BGRX -> planar I420 conversion with arbitrary row stride
    /// (supports macOS CGImage row padding, Windows DIB sections, and X11 GetImage).
    #[allow(dead_code)]
    pub fn from_bgra_strided(
        frame_id: u64,
        width: u32,
        height: u32,
        stride: usize,
        bgra: &[u8],
    ) -> Self {
        let w = (width & !1).max(2) as usize;
        let h = (height & !1).max(2) as usize;
        let mut y_plane = vec![0u8; w * h];
        let mut u_plane = vec![128u8; (w / 2) * (h / 2)];
        let mut v_plane = vec![128u8; (w / 2) * (h / 2)];

        for row in (0..h).step_by(2) {
            let r0 = row * stride;
            let r1 = (row + 1) * stride;
            if r1 + w * 4 > bgra.len() {
                break;
            }
            let y0_off = row * w;
            let y1_off = (row + 1) * w;
            let uv_off = (row / 2) * (w / 2);

            for col in (0..w).step_by(2) {
                let c0 = r0 + col * 4;
                let c1 = c0 + 4;
                let c2 = r1 + col * 4;
                let c3 = c2 + 4;

                let (b00, g00, r00) = (bgra[c0] as i32, bgra[c0 + 1] as i32, bgra[c0 + 2] as i32);
                let (b01, g01, r01) = (bgra[c1] as i32, bgra[c1 + 1] as i32, bgra[c1 + 2] as i32);
                let (b10, g10, r10) = (bgra[c2] as i32, bgra[c2 + 1] as i32, bgra[c2 + 2] as i32);
                let (b11, g11, r11) = (bgra[c3] as i32, bgra[c3 + 1] as i32, bgra[c3 + 2] as i32);

                y_plane[y0_off + col] = rgb_to_y(r00, g00, b00);
                y_plane[y0_off + col + 1] = rgb_to_y(r01, g01, b01);
                y_plane[y1_off + col] = rgb_to_y(r10, g10, b10);
                y_plane[y1_off + col + 1] = rgb_to_y(r11, g11, b11);

                let ra = (r00 + r01 + r10 + r11) >> 2;
                let ga = (g00 + g01 + g10 + g11) >> 2;
                let ba = (b00 + b01 + b10 + b11) >> 2;
                u_plane[uv_off + col / 2] = rgb_to_u(ra, ga, ba);
                v_plane[uv_off + col / 2] = rgb_to_v(ra, ga, ba);
            }
        }

        Self {
            frame_id,
            width: w as u32,
            height: h as u32,
            y: y_plane,
            u: u_plane,
            v: v_plane,
        }
    }

    /// Fast BT.601 integer RGBA/RGBX -> planar I420 conversion with arbitrary row stride
    /// (used by Android MediaProjection `ImageReader` RGBA_8888 frames).
    #[allow(dead_code)]
    pub fn from_rgba_strided(
        frame_id: u64,
        width: u32,
        height: u32,
        stride: usize,
        rgba: &[u8],
    ) -> Self {
        let w = (width & !1).max(2) as usize;
        let h = (height & !1).max(2) as usize;
        let mut y_plane = vec![0u8; w * h];
        let mut u_plane = vec![128u8; (w / 2) * (h / 2)];
        let mut v_plane = vec![128u8; (w / 2) * (h / 2)];

        for row in (0..h).step_by(2) {
            let r0 = row * stride;
            let r1 = (row + 1) * stride;
            if r1 + w * 4 > rgba.len() {
                break;
            }
            let y0_off = row * w;
            let y1_off = (row + 1) * w;
            let uv_off = (row / 2) * (w / 2);

            for col in (0..w).step_by(2) {
                let c0 = r0 + col * 4;
                let c1 = c0 + 4;
                let c2 = r1 + col * 4;
                let c3 = c2 + 4;

                let (r00, g00, b00) = (rgba[c0] as i32, rgba[c0 + 1] as i32, rgba[c0 + 2] as i32);
                let (r01, g01, b01) = (rgba[c1] as i32, rgba[c1 + 1] as i32, rgba[c1 + 2] as i32);
                let (r10, g10, b10) = (rgba[c2] as i32, rgba[c2 + 1] as i32, rgba[c2 + 2] as i32);
                let (r11, g11, b11) = (rgba[c3] as i32, rgba[c3 + 1] as i32, rgba[c3 + 2] as i32);

                y_plane[y0_off + col] = rgb_to_y(r00, g00, b00);
                y_plane[y0_off + col + 1] = rgb_to_y(r01, g01, b01);
                y_plane[y1_off + col] = rgb_to_y(r10, g10, b10);
                y_plane[y1_off + col + 1] = rgb_to_y(r11, g11, b11);

                let ra = (r00 + r01 + r10 + r11) >> 2;
                let ga = (g00 + g01 + g10 + g11) >> 2;
                let ba = (b00 + b01 + b10 + b11) >> 2;
                u_plane[uv_off + col / 2] = rgb_to_u(ra, ga, ba);
                v_plane[uv_off + col / 2] = rgb_to_v(ra, ga, ba);
            }
        }

        Self {
            frame_id,
            width: w as u32,
            height: h as u32,
            y: y_plane,
            u: u_plane,
            v: v_plane,
        }
    }
}

#[inline]
fn rgb_to_y(r: i32, g: i32, b: i32) -> u8 {
    (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16).clamp(0, 255) as u8
}

#[inline]
fn rgb_to_u(r: i32, g: i32, b: i32) -> u8 {
    (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128).clamp(0, 255) as u8
}

#[inline]
fn rgb_to_v(r: i32, g: i32, b: i32) -> u8 {
    (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128).clamp(0, 255) as u8
}

struct H264State {
    encoder: H264Encoder,
    width: u32,
    height: u32,
    bitrate_bps: u32,
    max_fps: u8,
    started_at: Instant,
}

/// Per-client stateful multi-codec encoder supporting:
/// - `VideoCodec::H264` (OpenH264 ScreenContentRealTime inter-frame streaming)
/// - `VideoCodec::DeltaTiles` (128x128 dirty-tile region JPEG diffing)
/// - `VideoCodec::Mjpeg` (classic full-frame JPEG)
pub struct SessionEncoder {
    settings: StreamSettings,
    viewport_cap: Option<(u32, u32)>,
    h264: Option<H264State>,
    last_hash: u64,
    last_sent_at: Instant,

    // Previous scaled I420 frame for DeltaTiles comparison
    prev_w: u32,
    prev_h: u32,
    prev_y: Vec<u8>,
    prev_u: Vec<u8>,
    prev_v: Vec<u8>,

    // Reusable scratch buffers to minimize per-frame allocations
    scaled_y: Vec<u8>,
    scaled_u: Vec<u8>,
    scaled_v: Vec<u8>,
    rgb_scratch: Vec<u8>,
}

impl SessionEncoder {
    pub fn new(settings: StreamSettings) -> Self {
        Self {
            settings: settings.clamped(),
            viewport_cap: None,
            h264: None,
            last_hash: 0,
            last_sent_at: Instant::now() - Duration::from_secs(10),
            prev_w: 0,
            prev_h: 0,
            prev_y: Vec::new(),
            prev_u: Vec::new(),
            prev_v: Vec::new(),
            scaled_y: Vec::new(),
            scaled_u: Vec::new(),
            scaled_v: Vec::new(),
            rgb_scratch: Vec::new(),
        }
    }

    pub fn update_settings(&mut self, next: StreamSettings) -> bool {
        let next = next.clamped();
        if next == self.settings {
            return false;
        }
        let codec_changed = next.codec != self.settings.codec;
        let scale_changed = next.scale_percent != self.settings.scale_percent;
        let quality_changed = next.quality != self.settings.quality;
        let fps_changed = next.max_fps != self.settings.max_fps;

        self.settings = next;

        if codec_changed || scale_changed || quality_changed || fps_changed {
            // Re-init H.264 on next frame when codec/bitrate/fps/scale changes
            if codec_changed || scale_changed || quality_changed || fps_changed {
                self.h264 = None;
            }
            if codec_changed || scale_changed {
                self.prev_w = 0;
                self.prev_h = 0;
            }
            self.last_hash = 0;
        }
        true
    }

    /// Adapt outgoing stream resolution dynamically to fit the client's active screen size
    /// (preserving host aspect ratio, clamped to even pixel dimensions). Pass `(0, 0)` to disable.
    pub fn set_client_viewport(&mut self, width: u32, height: u32) -> bool {
        let next = if width >= 160 && height >= 160 {
            Some((width.min(7680) & !1, height.min(4320) & !1))
        } else {
            None
        };
        if next == self.viewport_cap {
            return false;
        }
        self.viewport_cap = next;
        self.h264 = None;
        self.prev_w = 0;
        self.prev_h = 0;
        self.last_hash = 0;
        true
    }

    /// Encode a raw I420 frame according to the active codec & stream settings.
    /// Returns `Ok(None)` if the frame is unchanged and does not need to be sent.
    pub fn encode(
        &mut self,
        raw: &RawI420Frame,
        wire_frame_id: u64,
        force_keyframe: bool,
    ) -> Result<Option<ServerMessage>> {
        let (w, h, use_scaled) = self.prepare_scaled(raw);

        let msg = if use_scaled {
            let y_copy = self.scaled_y.clone();
            let u_copy = self.scaled_u.clone();
            let v_copy = self.scaled_v.clone();
            match self.settings.codec {
                VideoCodec::H264 => {
                    self.encode_h264(w, h, &y_copy, &u_copy, &v_copy, wire_frame_id, force_keyframe)?
                }
                VideoCodec::DeltaTiles => {
                    self.encode_delta_tiles(w, h, &y_copy, &u_copy, &v_copy, wire_frame_id, force_keyframe)?
                }
                VideoCodec::Mjpeg => {
                    self.encode_mjpeg(w, h, &y_copy, &u_copy, &v_copy, wire_frame_id, force_keyframe)?
                }
            }
        } else {
            match self.settings.codec {
                VideoCodec::H264 => {
                    self.encode_h264(w, h, &raw.y, &raw.u, &raw.v, wire_frame_id, force_keyframe)?
                }
                VideoCodec::DeltaTiles => {
                    self.encode_delta_tiles(w, h, &raw.y, &raw.u, &raw.v, wire_frame_id, force_keyframe)?
                }
                VideoCodec::Mjpeg => {
                    self.encode_mjpeg(w, h, &raw.y, &raw.u, &raw.v, wire_frame_id, force_keyframe)?
                }
            }
        };

        if msg.is_some() {
            self.last_sent_at = Instant::now();
        }
        Ok(msg)
    }

    fn prepare_scaled(&mut self, raw: &RawI420Frame) -> (u32, u32, bool) {
        let mut dst_w = if self.settings.scale_percent >= 100 {
            raw.width
        } else {
            (((raw.width as u64 * self.settings.scale_percent as u64) / 100).max(64) & !1) as u32
        };
        let mut dst_h = if self.settings.scale_percent >= 100 {
            raw.height
        } else {
            (((raw.height as u64 * self.settings.scale_percent as u64) / 100).max(64) & !1) as u32
        };

        if let Some((vp_w, vp_h)) = self.viewport_cap {
            let sx = vp_w as f64 / dst_w.max(2) as f64;
            let sy = vp_h as f64 / dst_h.max(2) as f64;
            let fit = sx.min(sy).min(1.0);
            if fit < 0.985 {
                dst_w = (((dst_w as f64 * fit).round() as u32).clamp(160, raw.width)) & !1;
                dst_h = (((dst_h as f64 * fit).round() as u32).clamp(160, raw.height)) & !1;
            }
        }

        if dst_w >= raw.width && dst_h >= raw.height {
            return (raw.width, raw.height, false);
        }

        scale_plane_nearest(
            &raw.y,
            raw.width as usize,
            raw.height as usize,
            dst_w as usize,
            dst_h as usize,
            &mut self.scaled_y,
        );
        scale_plane_nearest(
            &raw.u,
            (raw.width / 2) as usize,
            (raw.height / 2) as usize,
            (dst_w / 2) as usize,
            (dst_h / 2) as usize,
            &mut self.scaled_u,
        );
        scale_plane_nearest(
            &raw.v,
            (raw.width / 2) as usize,
            (raw.height / 2) as usize,
            (dst_w / 2) as usize,
            (dst_h / 2) as usize,
            &mut self.scaled_v,
        );

        (dst_w, dst_h, true)
    }

    fn encode_h264(
        &mut self,
        w: u32,
        h: u32,
        y: &[u8],
        u: &[u8],
        v: &[u8],
        wire_frame_id: u64,
        force_keyframe: bool,
    ) -> Result<Option<ServerMessage>> {
        // Do NOT hash-skip frames in H.264 mode: sampled hashing misses small mouse cursor
        // updates, whereas OpenH264 checks every macroblock at SIMD speed and encodes unchanged
        // regions in just a few dozen bytes.
        let target_bps = quality_to_h264_bitrate(self.settings.quality, w, h);
        let need_reinit = match &self.h264 {
            Some(st) => {
                st.width != w
                    || st.height != h
                    || st.bitrate_bps != target_bps
                    || st.max_fps != self.settings.max_fps
            }
            None => true,
        };

        if need_reinit {
            let cfg = EncoderConfig::new()
                .usage_type(UsageType::ScreenContentRealTime)
                .rate_control_mode(RateControlMode::Bitrate)
                .set_bitrate_bps(target_bps)
                .max_frame_rate(self.settings.max_fps as f32)
                .enable_skip_frame(false)
                .sps_pps_strategy(SpsPpsStrategy::ConstantId)
                .set_multiple_thread_idc(4)
                .debug(false);

            let enc = H264Encoder::with_api_config(OpenH264API::from_source(), cfg)
                .map_err(|e| anyhow!("OpenH264 encoder init failed: {e:?}"))?;

            info!(
                "Initialized OpenH264 encoder: {}x{} @ {} kbps, {} fps",
                w,
                h,
                target_bps / 1000,
                self.settings.max_fps
            );

            self.h264 = Some(H264State {
                encoder: enc,
                width: w,
                height: h,
                bitrate_bps: target_bps,
                max_fps: self.settings.max_fps,
                started_at: Instant::now(),
            });
        }

        let st = self.h264.as_mut().unwrap();
        if force_keyframe || need_reinit {
            st.encoder.force_intra_frame();
        }

        let yuv = YUVSlices::new(
            (y, u, v),
            (w as usize, h as usize),
            (w as usize, (w / 2) as usize, (w / 2) as usize),
        );

        let ts = Timestamp::from_millis(st.started_at.elapsed().as_millis() as u64);
        let bs = st
            .encoder
            .encode_at(&yuv, ts)
            .map_err(|e| anyhow!("OpenH264 encode failed: {e:?}"))?;

        let frame_type = bs.frame_type();
        if matches!(frame_type, FrameType::Skip | FrameType::Invalid) {
            return Ok(None);
        }

        let data = bs.to_vec();
        if data.is_empty() {
            return Ok(None);
        }

        let is_keyframe = matches!(frame_type, FrameType::IDR | FrameType::I);

        debug!(
            "H264 frame #{wire_frame_id}: {}x{} {} bytes (key={is_keyframe})",
            w,
            h,
            data.len()
        );

        Ok(Some(ServerMessage::VideoFrame {
            frame_id: wire_frame_id,
            width: w,
            height: h,
            encoding: FrameEncoding::H264 { is_keyframe },
            data,
        }))
    }

    fn encode_delta_tiles(
        &mut self,
        w: u32,
        h: u32,
        y: &[u8],
        u: &[u8],
        v: &[u8],
        wire_frame_id: u64,
        force_keyframe: bool,
    ) -> Result<Option<ServerMessage>> {
        let same_dims = self.prev_w == w
            && self.prev_h == h
            && self.prev_y.len() == y.len()
            && self.prev_u.len() == u.len()
            && self.prev_v.len() == v.len();

        let is_full = force_keyframe || !same_dims;

        if is_full {
            i420_region_to_rgb(w, y, u, v, 0, 0, w, h, &mut self.rgb_scratch);
            let jpeg_data = encode_rgb_slice_jpeg(&self.rgb_scratch, w, h, self.settings.quality)?;
            self.save_prev_frame(w, h, y, u, v);
            return Ok(Some(ServerMessage::TileFrame {
                frame_id: wire_frame_id,
                screen_width: w,
                screen_height: h,
                is_full: true,
                tiles: vec![DirtyTile {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                    jpeg_data,
                }],
            }));
        }

        // Scan 128x128 tile grid and collect changed tiles
        let cols = (w + TILE_SIZE - 1) / TILE_SIZE;
        let rows = (h + TILE_SIZE - 1) / TILE_SIZE;
        let total_tiles = (cols * rows) as usize;
        let mut dirty_coords: Vec<(u32, u32, u32, u32)> = Vec::new();

        for ty in 0..rows {
            let y0 = ty * TILE_SIZE;
            let th = (h - y0).min(TILE_SIZE);
            for tx in 0..cols {
                let x0 = tx * TILE_SIZE;
                let tw = (w - x0).min(TILE_SIZE);
                if tile_changed(
                    w as usize,
                    x0 as usize,
                    y0 as usize,
                    tw as usize,
                    th as usize,
                    y,
                    &self.prev_y,
                    u,
                    &self.prev_u,
                    v,
                    &self.prev_v,
                ) {
                    dirty_coords.push((x0, y0, tw, th));
                }
            }
        }

        if dirty_coords.is_empty() {
            return Ok(None);
        }

        // If >65% of tiles changed (e.g., full-screen scroll/video), send 1 compact full frame
        if dirty_coords.len() * 100 >= total_tiles * 65 {
            // Slightly cap quality during full-screen motion to prevent TCP stalls
            let motion_q = self.settings.quality.min(62);
            i420_region_to_rgb(w, y, u, v, 0, 0, w, h, &mut self.rgb_scratch);
            let jpeg_data = encode_rgb_slice_jpeg(&self.rgb_scratch, w, h, motion_q)?;
            self.save_prev_frame(w, h, y, u, v);
            return Ok(Some(ServerMessage::TileFrame {
                frame_id: wire_frame_id,
                screen_width: w,
                screen_height: h,
                is_full: true,
                tiles: vec![DirtyTile {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                    jpeg_data,
                }],
            }));
        }

        // Merge horizontally adjacent dirty tiles on the same row to cut JPEG header overhead
        let merged = merge_horizontal_tiles(&dirty_coords);
        let mut tiles = Vec::with_capacity(merged.len());
        // Slightly boost quality on small partial regions so desktop text looks razor-sharp
        let tile_q = (self.settings.quality.saturating_add(6)).clamp(35, 92);

        for (x0, y0, tw, th) in merged {
            i420_region_to_rgb(w, y, u, v, x0, y0, tw, th, &mut self.rgb_scratch);
            let jpeg_data = encode_rgb_slice_jpeg(&self.rgb_scratch, tw, th, tile_q)?;
            tiles.push(DirtyTile {
                x: x0,
                y: y0,
                width: tw,
                height: th,
                jpeg_data,
            });
        }

        self.save_prev_frame(w, h, y, u, v);

        Ok(Some(ServerMessage::TileFrame {
            frame_id: wire_frame_id,
            screen_width: w,
            screen_height: h,
            is_full: false,
            tiles,
        }))
    }

    fn encode_mjpeg(
        &mut self,
        w: u32,
        h: u32,
        y: &[u8],
        u: &[u8],
        v: &[u8],
        wire_frame_id: u64,
        force_keyframe: bool,
    ) -> Result<Option<ServerMessage>> {
        let hash = fast_sample_hash(y, u, v);
        if !force_keyframe
            && hash == self.last_hash
            && self.last_sent_at.elapsed() < Duration::from_secs(2)
        {
            return Ok(None);
        }
        self.last_hash = hash;

        i420_region_to_rgb(w, y, u, v, 0, 0, w, h, &mut self.rgb_scratch);
        let data = encode_rgb_slice_jpeg(&self.rgb_scratch, w, h, self.settings.quality)?;

        Ok(Some(ServerMessage::VideoFrame {
            frame_id: wire_frame_id,
            width: w,
            height: h,
            encoding: FrameEncoding::Jpeg,
            data,
        }))
    }

    fn save_prev_frame(&mut self, w: u32, h: u32, y: &[u8], u: &[u8], v: &[u8]) {
        self.prev_w = w;
        self.prev_h = h;
        self.prev_y.clear();
        self.prev_y.extend_from_slice(y);
        self.prev_u.clear();
        self.prev_u.extend_from_slice(u);
        self.prev_v.clear();
        self.prev_v.extend_from_slice(v);
    }
}

/// Map UI quality (20..95) + resolution to a practical H.264 target bitrate (bps) for Cloudflare Tunnel.
fn quality_to_h264_bitrate(quality: u8, w: u32, h: u32) -> u32 {
    let q = quality.clamp(20, 95) as f64;
    // Scale baseline bitrate proportionally to pixel area relative to 1080p
    let area_ratio = ((w as f64 * h as f64) / (1920.0 * 1080.0)).clamp(0.25, 2.0);
    // At 1080p: Q25 -> ~1.0 Mbps, Q55 -> ~2.4 Mbps, Q68 -> ~3.5 Mbps, Q85 -> ~6.0 Mbps, Q95 -> ~8.0 Mbps
    let base_mbps = 0.8 + ((q - 20.0) / 75.0).powf(1.4) * 7.2;
    let bps = (base_mbps * 1_000_000.0 * area_ratio) as u32;
    bps.clamp(500_000, 12_000_000)
}

fn encode_rgb_slice_jpeg(rgb: &[u8], w: u32, h: u32, quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(((w * h) / 8).max(1024) as usize);
    let enc = JpegEncoder::new(&mut out, quality.clamp(20, 95));
    enc.encode(rgb, w as u16, h as u16, ColorType::Rgb)
        .context("JPEG tile/frame encode failed")?;
    Ok(out)
}

fn scale_plane_nearest(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    dst: &mut Vec<u8>,
) {
    dst.resize(dst_w * dst_h, 0);
    for y in 0..dst_h {
        let sy = (y * src_h) / dst_h;
        let srow = sy * src_w;
        let drow = y * dst_w;
        for x in 0..dst_w {
            let sx = (x * src_w) / dst_w;
            dst[drow + x] = src[srow + sx];
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn tile_changed(
    stride_y: usize,
    x0: usize,
    y0: usize,
    tw: usize,
    th: usize,
    cur_y: &[u8],
    prev_y: &[u8],
    cur_u: &[u8],
    prev_u: &[u8],
    cur_v: &[u8],
    prev_v: &[u8],
) -> bool {
    for row in y0..(y0 + th) {
        let off = row * stride_y + x0;
        if cur_y[off..off + tw] != prev_y[off..off + tw] {
            return true;
        }
    }
    let stride_uv = stride_y / 2;
    let ux0 = x0 / 2;
    let uy0 = y0 / 2;
    let utw = (tw + 1) / 2;
    let uth = (th + 1) / 2;
    for row in uy0..(uy0 + uth) {
        let off = row * stride_uv + ux0;
        if cur_u[off..off + utw] != prev_u[off..off + utw]
            || cur_v[off..off + utw] != prev_v[off..off + utw]
        {
            return true;
        }
    }
    false
}

fn merge_horizontal_tiles(coords: &[(u32, u32, u32, u32)]) -> Vec<(u32, u32, u32, u32)> {
    let mut out: Vec<(u32, u32, u32, u32)> = Vec::with_capacity(coords.len());
    for &(x, y, w, h) in coords {
        if let Some(last) = out.last_mut() {
            if last.1 == y && last.3 == h && last.0 + last.2 == x {
                last.2 += w;
                continue;
            }
        }
        out.push((x, y, w, h));
    }
    out
}

/// Fast integer BT.601 YUV420 -> RGB24 conversion for an arbitrary sub-rectangle `(x0, y0, tw, th)`.
fn i420_region_to_rgb(
    full_w: u32,
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    x0: u32,
    y0: u32,
    tw: u32,
    th: u32,
    out_rgb: &mut Vec<u8>,
) {
    let fw = full_w as usize;
    let uvw = fw / 2;
    let x0 = x0 as usize;
    let y0 = y0 as usize;
    let tw = tw as usize;
    let th = th as usize;
    out_rgb.resize(tw * th * 3, 0);

    for dy in 0..th {
        let sy = y0 + dy;
        let y_row = sy * fw;
        let uv_row = (sy >> 1) * uvw;
        let dst_row = dy * tw * 3;
        for dx in 0..tw {
            let sx = x0 + dx;
            let yv = (y_plane[y_row + sx] as i32 - 16).max(0);
            let uv_idx = uv_row + (sx >> 1);
            let u = u_plane[uv_idx] as i32 - 128;
            let v = v_plane[uv_idx] as i32 - 128;

            let c = 298 * yv;
            let r = ((c + 409 * v + 128) >> 8).clamp(0, 255) as u8;
            let g = ((c - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
            let b = ((c + 516 * u + 128) >> 8).clamp(0, 255) as u8;

            let di = dst_row + dx * 3;
            out_rgb[di] = r;
            out_rgb[di + 1] = g;
            out_rgb[di + 2] = b;
        }
    }
}

fn fast_sample_hash(y: &[u8], u: &[u8], v: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut i = 0;
    while i < y.len() {
        h ^= y[i] as u64;
        h = h.wrapping_mul(0x100000001b3);
        i += 8;
    }
    let mut j = 0;
    while j < u.len() {
        h ^= (u[j] as u64) | ((v[j] as u64) << 8);
        h = h.wrapping_mul(0x100000001b3);
        j += 16;
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::decoder::Decoder as H264Decoder;
    use openh264::formats::YUVSource;

    #[test]
    fn h264_and_delta_tile_roundtrip() {
        let w = 256u32;
        let h = 144u32;
        let mut rgb = vec![30u8; (w * h * 3) as usize];
        let frame1 = RawI420Frame::from_rgb24(1, w, h, &rgb);

        // 1. Test H.264 encode + decode roundtrip
        let mut enc = SessionEncoder::new(StreamSettings {
            codec: VideoCodec::H264,
            quality: 70,
            max_fps: 30,
            scale_percent: 100,
        });
        let msg1 = enc.encode(&frame1, 1, true).unwrap().unwrap();
        let bytes1 = match msg1 {
            ServerMessage::VideoFrame {
                encoding: FrameEncoding::H264 { is_keyframe },
                data,
                ..
            } => {
                assert!(is_keyframe);
                data
            }
            other => panic!("expected H264 VideoFrame, got {other:?}"),
        };

        let mut dec = H264Decoder::new().unwrap();
        let yuv = dec.decode(&bytes1).unwrap().unwrap();
        assert_eq!(yuv.dimensions(), (w as usize, h as usize));

        // 2. Test DeltaTiles: small region change produces only 1 dirty tile (not full screen)
        enc.update_settings(StreamSettings {
            codec: VideoCodec::DeltaTiles,
            quality: 75,
            max_fps: 30,
            scale_percent: 100,
        });
        let full_msg = enc.encode(&frame1, 2, true).unwrap().unwrap();
        assert!(matches!(full_msg, ServerMessage::TileFrame { is_full: true, .. }));

        // Static frame -> None
        assert!(enc.encode(&frame1, 3, false).unwrap().is_none());

        // Modify a small 16x16 square at top-left
        for y in 0..16 {
            for x in 0..16 {
                let idx = ((y * w + x) * 3) as usize;
                rgb[idx] = 240;
                rgb[idx + 1] = 200;
                rgb[idx + 2] = 50;
            }
        }
        let frame2 = RawI420Frame::from_rgb24(2, w, h, &rgb);
        let delta_msg = enc.encode(&frame2, 4, false).unwrap().unwrap();
        match delta_msg {
            ServerMessage::TileFrame { is_full, tiles, .. } => {
                assert!(!is_full);
                assert_eq!(tiles.len(), 1);
                assert_eq!((tiles[0].x, tiles[0].y), (0, 0));
            }
            other => panic!("expected partial TileFrame, got {other:?}"),
        }
    }
}
