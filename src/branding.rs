pub fn rgba(size: usize) -> Vec<u8> {
    let mut pixels = vec![0; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let inset = size / 6;
            let end = size - inset;
            let inside = x >= inset && x < end && y >= inset && y < end;
            let glyph = inside
                && (x < inset + size / 7
                    || x >= end - size / 7
                    || (x as isize - y as isize).unsigned_abs() < size / 9);
            let color = if glyph { 255 } else { 0 };
            pixels[(y * size + x) * 4..(y * size + x) * 4 + 4]
                .copy_from_slice(&[color, color, color, 255]);
        }
    }
    pixels
}
pub fn icon() -> eframe::egui::IconData {
    eframe::egui::IconData {
        rgba: rgba(64),
        width: 64,
        height: 64,
    }
}
