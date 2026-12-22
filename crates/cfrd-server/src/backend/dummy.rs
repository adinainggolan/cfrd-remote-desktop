use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use cfrd_protocol::InputEvent;
use tokio::sync::{mpsc, watch};
use tracing::debug;

use super::DisplayHandle;
use crate::encoder::RawI420Frame;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

#[derive(Default)]
struct DummyCursor {
    x: f32,
    y: f32,
    pressed: bool,
    clicks: u64,
}

/// Synthetic 60 FPS animated test pattern backend (no X11/Wayland display needed).
pub async fn start() -> Result<DisplayHandle> {
    let (frames_tx, frames_rx) = watch::channel(None);
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<InputEvent>();

    let cursor = Arc::new(Mutex::new(DummyCursor {
        x: 0.5,
        y: 0.5,
        pressed: false,
        clicks: 0,
    }));

    let cursor_in = cursor.clone();
    tokio::spawn(async move {
        while let Some(ev) = input_rx.recv().await {
            let mut c = cursor_in.lock().unwrap();
            match ev {
                InputEvent::MouseMove { x, y } => {
                    c.x = x.clamp(0.0, 1.0);
                    c.y = y.clamp(0.0, 1.0);
                }
                InputEvent::MouseButton { pressed, .. } => {
                    c.pressed = pressed;
                    if pressed {
                        c.clicks += 1;
                    }
                }
                other => debug!("Dummy backend received input: {other:?}"),
            }
        }
    });

    std::thread::Builder::new()
        .name("cfrd-dummy-capture".into())
        .spawn(move || {
            let mut rgb = vec![0u8; (WIDTH * HEIGHT * 3) as usize];
            let mut frame_id: u64 = 0;
            let frame_interval = Duration::from_millis(16);

            loop {
                let start_t = Instant::now();
                frame_id += 1;

                let (cx, cy, pressed) = {
                    let c = cursor.lock().unwrap();
                    ((c.x * WIDTH as f32) as i32, (c.y * HEIGHT as f32) as i32, c.pressed)
                };

                // Static background with moving indicator bar + interactive cursor (great for H.264 & DeltaTiles!)
                for y in 0..HEIGHT {
                    let row = (y * WIDTH * 3) as usize;
                    let g = ((y * 180) / HEIGHT) as u8;
                    for x in 0..WIDTH {
                        let idx = row + (x * 3) as usize;
                        rgb[idx] = 24;
                        rgb[idx + 1] = g / 3 + 28;
                        rgb[idx + 2] = 54 + ((x * 80) / WIDTH) as u8;
                    }
                }

                let bar_x = ((frame_id * 8) % WIDTH as u64) as i32;
                draw_rect(&mut rgb, WIDTH, HEIGHT, bar_x - 30, 40, bar_x + 30, 64, [245, 130, 32]);
                let cross_color = if pressed { [255, 64, 64] } else { [255, 255, 255] };
                draw_rect(&mut rgb, WIDTH, HEIGHT, cx - 18, cy - 2, cx + 18, cy + 2, cross_color);
                draw_rect(&mut rgb, WIDTH, HEIGHT, cx - 2, cy - 18, cx + 2, cy + 18, cross_color);

                let frame = RawI420Frame::from_rgb24(frame_id, WIDTH, HEIGHT, &rgb);
                let _ = frames_tx.send(Some(Arc::new(frame)));

                if let Some(rem) = frame_interval.checked_sub(start_t.elapsed()) {
                    std::thread::sleep(rem);
                }
            }
        })?;

    Ok(DisplayHandle {
        backend_name: "Dummy (Test Pattern)".to_string(),
        initial_size: (WIDTH, HEIGHT),
        frames_rx,
        input_tx,
    })
}

fn draw_rect(rgb: &mut [u8], w: u32, h: u32, x0: i32, y0: i32, x1: i32, y1: i32, color: [u8; 3]) {
    let x0 = x0.clamp(0, w as i32 - 1) as u32;
    let x1 = x1.clamp(0, w as i32 - 1) as u32;
    let y0 = y0.clamp(0, h as i32 - 1) as u32;
    let y1 = y1.clamp(0, h as i32 - 1) as u32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let idx = ((y * w + x) * 3) as usize;
            rgb[idx] = color[0];
            rgb[idx + 1] = color[1];
            rgb[idx + 2] = color[2];
        }
    }
}
