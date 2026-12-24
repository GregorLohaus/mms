//! Pictures of the window as PNG files: for agents, and for reports of what went wrong.

use eframe::egui::ColorImage;

pub fn write_png(path: &std::path::Path, image: &ColorImage) -> Result<(), String> {
    std::fs::write(path, png(image)?).map_err(|e| e.to_string())
}

pub fn png(image: &ColorImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.size[0] as u32, image.size[1] as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    let data: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
    writer.write_image_data(&data).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(out)
}
