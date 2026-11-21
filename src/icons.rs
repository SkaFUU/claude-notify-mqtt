//! Tray icons drawn in code: round badge with three dots ("…" = message).

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Look {
    On,
    Off,
    Error,
}

pub fn icon(look: Look) -> tray_icon::Icon {
    const S: usize = 32;
    let (r, g, b) = match look {
        Look::On => (0x2e, 0x9d, 0x4f),
        Look::Off => (0x8a, 0x8a, 0x8a),
        Look::Error => (0xd1, 0x34, 0x38),
    };
    let mut px = vec![0u8; S * S * 4];
    let c = (S as f32 - 1.0) / 2.0;
    let rad = S as f32 / 2.0 - 0.5;
    for y in 0..S {
        for x in 0..S {
            let (fx, fy) = (x as f32, y as f32);
            let d = ((fx - c).powi(2) + (fy - c).powi(2)).sqrt();
            let a = (rad - d + 0.5).clamp(0.0, 1.0);
            if a <= 0.0 {
                continue;
            }
            let mut col = (r, g, b);
            // three white dots
            for dx in [-8.0f32, 0.0, 8.0] {
                let dd = ((fx - (c + dx)).powi(2) + (fy - c).powi(2)).sqrt();
                let w = (3.2 - dd + 0.5).clamp(0.0, 1.0);
                if w > 0.0 {
                    let mix = |a: u8| (a as f32 * (1.0 - w) + 255.0 * w) as u8;
                    col = (mix(col.0), mix(col.1), mix(col.2));
                }
            }
            // "off": diagonal slash
            if look == Look::Off {
                let dist = ((fx - fy) / std::f32::consts::SQRT_2).abs();
                let w = (1.6 - dist + 0.5).clamp(0.0, 1.0) * if d < rad - 3.0 { 1.0 } else { 0.0 };
                if w > 0.0 {
                    let mix = |a: u8| (a as f32 * (1.0 - w) + 255.0 * w) as u8;
                    col = (mix(col.0), mix(col.1), mix(col.2));
                }
            }
            let i = (y * S + x) * 4;
            px[i] = col.0;
            px[i + 1] = col.1;
            px[i + 2] = col.2;
            px[i + 3] = (a * 255.0) as u8;
        }
    }
    tray_icon::Icon::from_rgba(px, S as u32, S as u32).expect("icon")
}
