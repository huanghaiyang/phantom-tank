//! 图片读写辅助。

use anyhow::{Context, Result};
use image::{ImageFormat, RgbImage, RgbaImage};
use std::path::Path;

/// 读取任意常见格式图片并转换为 RGB8。
pub fn load_rgb(path: &Path) -> Result<RgbImage> {
    let img = image::ImageReader::open(path)
        .with_context(|| format!("无法打开图片：{}", path.display()))?
        .with_guessed_format()
        .with_context(|| format!("无法识别图片格式：{}", path.display()))?
        .decode()
        .with_context(|| format!("无法解码图片：{}", path.display()))?;
    Ok(img.to_rgb8())
}

/// 把 RGBA 图保存为 PNG（必须保留 alpha 通道，幻影坦克只能存成带透明的 PNG）。
pub fn save_rgba_png(img: &RgbaImage, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("无法创建目录：{}", parent.display()))?;
        }
    }
    img.save_with_format(path, ImageFormat::Png)
        .with_context(|| format!("保存 PNG 失败：{}", path.display()))
}

/// 把 RGB 图保存为 PNG（用于导出白底 / 黑底预览图）。
pub fn save_rgb_png(img: &RgbImage, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("无法创建目录：{}", parent.display()))?;
        }
    }
    img.save_with_format(path, ImageFormat::Png)
        .with_context(|| format!("保存 PNG 失败：{}", path.display()))
}