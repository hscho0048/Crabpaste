use anyhow::{anyhow, Result};
use eframe::egui;
use tray::Icon;

pub fn window_icon() -> egui::IconData {
    let (rgba, width, height) = build_icon_rgba(64);
    egui::IconData {
        rgba,
        width,
        height,
    }
}

pub fn tray_icon() -> Result<Icon> {
    let (rgba, width, height) = build_icon_rgba(64);
    Icon::from_rgba(rgba, width, height).map_err(|err| anyhow!("invalid tray icon data: {err}"))
}

fn build_icon_rgba(size: u32) -> (Vec<u8>, u32, u32) {
    let mut rgba = vec![0_u8; (size * size * 4) as usize];

    for y in 0..size {
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;

            let bg = if x < size / 2 {
                [24_u8, 83_u8, 191_u8, 255_u8]
            } else {
                [16_u8, 163_u8, 127_u8, 255_u8]
            };

            rgba[idx..idx + 4].copy_from_slice(&bg);
        }
    }

    draw_rounded_rect(&mut rgba, size, 15, 14, 24, 30, 6, [245, 247, 250, 255]);
    draw_rounded_rect(&mut rgba, size, 27, 20, 24, 30, 6, [255, 255, 255, 255]);

    draw_rect(&mut rgba, size, 20, 24, 14, 3, [24, 83, 191, 255]);
    draw_rect(&mut rgba, size, 20, 30, 14, 3, [24, 83, 191, 180]);
    draw_rect(&mut rgba, size, 32, 28, 14, 3, [16, 163, 127, 255]);
    draw_rect(&mut rgba, size, 32, 34, 14, 3, [16, 163, 127, 180]);

    (rgba, size, size)
}

fn draw_rect(rgba: &mut [u8], size: u32, x: u32, y: u32, width: u32, height: u32, color: [u8; 4]) {
    for yy in y..(y + height).min(size) {
        for xx in x..(x + width).min(size) {
            set_pixel(rgba, size, xx, yy, color);
        }
    }
}

fn draw_rounded_rect(
    rgba: &mut [u8],
    size: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    radius: u32,
    color: [u8; 4],
) {
    for yy in y..(y + height).min(size) {
        for xx in x..(x + width).min(size) {
            let local_x = xx.saturating_sub(x);
            let local_y = yy.saturating_sub(y);
            let within_x = local_x >= radius && local_x + radius < width;
            let within_y = local_y >= radius && local_y + radius < height;

            let should_fill = if within_x || within_y {
                true
            } else {
                let corner_x = if local_x < radius {
                    radius - local_x
                } else {
                    local_x + radius + 1 - width
                };
                let corner_y = if local_y < radius {
                    radius - local_y
                } else {
                    local_y + radius + 1 - height
                };
                corner_x * corner_x + corner_y * corner_y <= radius * radius
            };

            if should_fill {
                set_pixel(rgba, size, xx, yy, color);
            }
        }
    }
}

fn set_pixel(rgba: &mut [u8], size: u32, x: u32, y: u32, color: [u8; 4]) {
    if x >= size || y >= size {
        return;
    }
    let idx = ((y * size + x) * 4) as usize;
    rgba[idx..idx + 4].copy_from_slice(&color);
}
