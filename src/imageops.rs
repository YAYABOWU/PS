use crate::config::DEFAULT_BACKGROUND_COLOR;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::codecs::webp::WebPEncoder;
use image::imageops::{resize, FilterType};
use image::{DynamicImage, ExtendedColorType, ImageEncoder, RgbImage, RgbaImage};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

/// 解析 `#RRGGBB` 颜色，非法时返回默认值。
pub fn parse_hex_color(value: &str, default: (u8, u8, u8)) -> (u8, u8, u8) {
    let s = value.trim();
    if s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit()) {
        let r = u8::from_str_radix(&s[1..3], 16).unwrap_or(default.0);
        let g = u8::from_str_radix(&s[3..5], 16).unwrap_or(default.1);
        let b = u8::from_str_radix(&s[5..7], 16).unwrap_or(default.2);
        (r, g, b)
    } else {
        default
    }
}

fn py_round(x: f64) -> f64 {
    // Python 3 的 round 对 .5 采用“银行家舍入”（取偶）
    let floor = x.floor();
    let diff = x - floor;
    let r = if (diff - 0.5).abs() < 1e-12 {
        if (floor as i64) % 2 == 0 {
            floor
        } else {
            floor + 1.0
        }
    } else {
        x.round()
    };
    r
}

/// 按最大宽/高（0 表示不限）等比缩小，不放大；返回 (new_width, new_height)。
pub fn compute_target_size(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (width, height);
    }
    let mut scale = 1.0f64;
    if max_width > 0 && width > max_width {
        scale = scale.min(max_width as f64 / width as f64);
    }
    if max_height > 0 && height > max_height {
        scale = scale.min(max_height as f64 / height as f64);
    }
    if scale >= 1.0 {
        return (width, height);
    }
    let nw = (py_round(width as f64 * scale) as i64).max(1) as u32;
    let nh = (py_round(height as f64 * scale) as i64).max(1) as u32;
    (nw, nh)
}

fn decode_image(path: &Path) -> Result<DynamicImage, String> {
    let reader = image::ImageReader::open(path)
        .map_err(|e| format!("无法打开图片 {}: {}", path.display(), e))?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    reader.decode().map_err(|e| format!("无法解码图片 {}: {}", path.display(), e))
}

fn resize_rgba(buf: RgbaImage, max_width: u32, max_height: u32) -> RgbaImage {
    let target = compute_target_size(buf.width(), buf.height(), max_width, max_height);
    if target != (buf.width(), buf.height()) {
        resize(&buf, target.0, target.1, FilterType::Lanczos3)
    } else {
        buf
    }
}

fn resize_rgb(buf: RgbImage, max_width: u32, max_height: u32) -> RgbImage {
    let target = compute_target_size(buf.width(), buf.height(), max_width, max_height);
    if target != (buf.width(), buf.height()) {
        resize(&buf, target.0, target.1, FilterType::Lanczos3)
    } else {
        buf
    }
}

fn tmp_path_for(dest: &Path, suffix: &str) -> std::path::PathBuf {
    let mut s = dest.as_os_str().to_os_string();
    s.push(suffix);
    std::path::PathBuf::from(s)
}

/// PNG（可带透明通道）合成到背景色、按需等比缩小并保存为 JPG（先写临时文件再原子替换）。
pub fn export_jpg_from_png(
    temp_png: &Path,
    output_file: &Path,
    quality: i64,
    background_color: &str,
    max_width: u32,
    max_height: u32,
) -> Result<(), String> {
    let img = decode_image(temp_png)?;
    let bg = parse_hex_color(background_color, parse_hex_color(DEFAULT_BACKGROUND_COLOR, (255, 255, 255)));
    let has_alpha = img.color().has_alpha();
    let rgb: RgbImage = if has_alpha {
        let rgba = img.into_rgba8();
        let (w, h) = (rgba.width(), rgba.height());
        let mut out = RgbImage::new(w, h);
        for (x, y, p) in rgba.enumerate_pixels() {
            let a = p[3] as u32;
            let inv = 255 - a;
            let r = ((p[0] as u32 * a + bg.0 as u32 * inv + 127) / 255) as u8;
            let g = ((p[1] as u32 * a + bg.1 as u32 * inv + 127) / 255) as u8;
            let b = ((p[2] as u32 * a + bg.2 as u32 * inv + 127) / 255) as u8;
            out.put_pixel(x, y, image::Rgb([r, g, b]));
        }
        out
    } else {
        img.into_rgb8()
    };
    let rgb = resize_rgb(rgb, max_width, max_height);
    let q = quality.clamp(1, 100) as u8;
    let tmp = tmp_path_for(output_file, ".tmp.jpg");
    let result = (|| -> Result<(), String> {
        if let Some(parent) = output_file.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let file = File::create(&tmp).map_err(|e| e.to_string())?;
        let mut writer = BufWriter::new(file);
        let mut encoder = JpegEncoder::new_with_quality(&mut writer, q);
        encoder
            .encode_image(&DynamicImage::ImageRgb8(rgb))
            .map_err(|e| e.to_string())?;
        use std::io::Write;
        writer.flush().map_err(|e| e.to_string())?;
        drop(writer);
        std::fs::rename(&tmp, output_file).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// 把临时 PNG 转为 WebP（保留透明通道、按需等比缩放，先写临时文件再原子替换）。
/// 说明：纯 Rust 实现使用无损 WebP 编码（image-webp），`_quality` 仅为接口兼容保留。
pub fn export_webp_from_png(
    temp_png: &Path,
    output_file: &Path,
    _quality: i64,
    max_width: u32,
    max_height: u32,
) -> Result<(), String> {
    let img = decode_image(temp_png)?;
    let rgba = resize_rgba(img.into_rgba8(), max_width, max_height);
    let tmp = tmp_path_for(output_file, ".tmp.webp");
    let result = (|| -> Result<(), String> {
        if let Some(parent) = output_file.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let file = File::create(&tmp).map_err(|e| e.to_string())?;
        let mut writer = BufWriter::new(file);
        let encoder = WebPEncoder::new_lossless(&mut writer);
        encoder
            .write_image(rgba.as_raw(), rgba.width(), rgba.height(), ExtendedColorType::Rgba8)
            .map_err(|e| e.to_string())?;
        use std::io::Write;
        writer.flush().map_err(|e| e.to_string())?;
        drop(writer);
        std::fs::rename(&tmp, output_file).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// 按需缩放并（可选）重新压缩 PNG；写临时文件后原子替换，避免失败时破坏原图。
/// 返回是否真正重写了目标文件。
pub fn postprocess_png(
    png_file: &Path,
    max_width: u32,
    max_height: u32,
    optimize: bool,
    output_file: Option<&Path>,
) -> Result<bool, String> {
    let dest = output_file.unwrap_or(png_file);
    let img = decode_image(png_file)?;
    let target = compute_target_size(img.width(), img.height(), max_width, max_height);
    let needs_resize = target != (img.width(), img.height());
    if !needs_resize && !optimize {
        if dest != png_file {
            let data = std::fs::read(png_file).map_err(|e| e.to_string())?;
            let tmp = tmp_path_for(dest, ".tmp.png");
            let res = (|| -> Result<(), String> {
                std::fs::write(&tmp, &data).map_err(|e| e.to_string())?;
                std::fs::rename(&tmp, dest).map_err(|e| e.to_string())?;
                Ok(())
            })();
            if res.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            res?;
            return Ok(true);
        }
        return Ok(false);
    }
    let img = if needs_resize {
        let resized = if img.color().has_alpha() {
            DynamicImage::ImageRgba8(resize_rgba(img.into_rgba8(), max_width, max_height))
        } else {
            DynamicImage::ImageRgb8(resize_rgb(img.into_rgb8(), max_width, max_height))
        };
        resized
    } else {
        img
    };
    let tmp = tmp_path_for(dest, ".tmp.png");
    let result = (|| -> Result<(), String> {
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let file = File::create(&tmp).map_err(|e| e.to_string())?;
        let mut writer = BufWriter::new(file);
        let (compression, filter) = if optimize {
            (CompressionType::Best, PngFilterType::Adaptive)
        } else {
            (CompressionType::Default, PngFilterType::Adaptive)
        };
        let encoder = PngEncoder::new_with_quality(&mut writer, compression, filter);
        let color = img.color().into();
        encoder
            .write_image(img.as_bytes(), img.width(), img.height(), color)
            .map_err(|e| e.to_string())?;
        use std::io::Write;
        writer.flush().map_err(|e| e.to_string())?;
        drop(writer);
        std::fs::rename(&tmp, dest).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result?;
    Ok(true)
}
