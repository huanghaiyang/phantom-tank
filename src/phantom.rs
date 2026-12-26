//! 幻影坦克核心算法（纯 CPU、多线程）
//!
//! # 原理
//!
//! PNG 的 alpha 是「非预乘」的。看图软件把带透明的图片叠到背景色 `B` 上时按
//! `out = C * α + B * (1 - α)` 混合。取 `B = 255`（白底）和 `B = 0`（黑底），
//! 同一个像素会呈现两种结果：
//!
//! - 白底：`W = C * α + 255 * (1 - α)`
//! - 黑底：`H = C * α`
//!
//! 两式相减得 `α = 1 - (W - H) / 255`，代回得 `C = H / α`。
//! 只要每个像素在每个通道上满足 `0 <= H <= W <= 255`，就能精确解出 `(C, α)`：
//! 同一张 PNG 在白底上显示「表图」，在黑底上显示「里图」。
//!
//! 为了让约束恒成立，生成时先把表图的亮度压进 `[T, 255]`，把里图的亮度压进
//! `[0, T]`（`T` 为可调的分离阈值，默认 128）：
//!
//! - 表图：`W = T + (255 - T) * S / 255`
//! - 里图：`H = T * H_src / 255`
//!
//! 于是 `W >= T >= H` 必然成立。灰度模式下逐像素解方程即可完全还原两张图。
//!
//! # 彩色模式
//!
//! PNG 每个像素只有一个 α，而 `W - H` 必须是「与通道无关的灰度差」：白底和黑底结果的
//! **色度（色相 + 饱和度）必然完全相同**（加一个灰度不会改变通道差），不可能让两张图各自
//! 保留原色，也不可能让一张图彩色、另一张完全没有它的色度影子。所有彩色模式都是在这条
//! 约束下分配「共享色度」与「白底亮度 / 黑底亮度」：
//!
//! `W_c = Y_W + k * c_c`，`H_c = Y_H + k * c_c`，`c` 是共享色度向量，`Y_W >= Y_H`。
//!
//! - **表图真彩（`ColorSurface`，默认推荐）**：色度取自表图 `c = S - Y_S`。白底
//!   `W = Y_W + k * c`，`Y_W = T + (255 - T) * Y_S / 255` 把亮度抬进 `[T, 255]`；黑底
//!   `H = Y_H + k * c`，其中 `Y_H = yh_min + v * (Y_W - yh_min)`（`v = max_c H_c` 是里图亮度）。
//!   `k` 取白底不溢出 255、黑底留得下色度的最大值；`yh_min = k * m_neg` 是托住这份色度的
//!   **最小**黑底亮度下限（刚好让最深的通道落到 0，不再额外垫一层灰）。于是：
//!   - 白底：明亮、色相不变、饱和度尽量保留；
//!   - 黑底：里图明暗 + 表图色相；里图暗处只剩不可避免的「纯色度」影子（亮度已是理论下限）。
//!   - 里图越亮（`v → 1`）两底越接近同一张图（`H → W`）；里图纯黑处 `H = yh_min + k * c`。
//! - **均衡（`ColorBalance`）**：两张都是彩图时用。共享色度按里图亮度加权混合：
//!   `c = (1 - β) * (S - Y_S) + β * (H - Y_H)`，`β = 0.5 * v`——里图暗处色度全归表图（表图
//!   保持最艳），里图亮处（例如黑底上的彩色霓虹花）分走一半，于是两张都能保住一部分自己的
//!   颜色，而不是一方把另一方完全染色。亮度分配与表图真彩相同。
//! - **里图真彩（`ColorHidden`）**：黑底精确还原里图颜色；白底表图保留明暗结构，色度随里图。
//!   取 `d = max_c(W_c - H_c)` 作为灰度差，并保证 `C ≤ 255`。
//!
//! 另外提供 `chroma_keep`（0..=1）：给共享色度乘一个比例。调低 → 白底表图变淡、黑底暗处的
//! 色度影子同步变淡；调到 0 → 两张都退化为无彩（黑底完全干净）。
//!
//! 这是单通道透明度的数学约束，不存在「两张图各自保留原色」的精确解；想要两张都精确
//! 还原请用灰度模式。

use anyhow::{Result, bail};
use image::imageops::FilterType;
use image::{Rgb, RgbImage, RgbaImage};
use rayon::prelude::*;

/// 分离模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 灰度模式：两张图都能精确还原，最经典的幻影坦克效果。
    Gray,
    /// 彩色（表图真彩，默认推荐）：白底表图保留原色（整体提亮、色相不变、饱和度受白底余量约束）；
    /// 黑底里图 = 里图的明暗 + 表图的色相，暗处的亮度下限刚好托住色度（无额外灰底）。
    ColorSurface,
    /// 彩色（均衡）：两张都是彩图时用——共享色度按里图亮度加权折中（里图越亮越分走一部分色度），
    /// 里图暗处色度全归表图，两张都能保住一部分自己的颜色。
    ColorBalance,
    /// 彩色（里图真彩）：黑底精确还原里图颜色；白底表图保留明暗结构，色度随里图。
    ColorHidden,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Gray => "灰度（经典）",
            Mode::ColorSurface => "彩色（表图真彩）",
            Mode::ColorBalance => "彩色（均衡）",
            Mode::ColorHidden => "彩色（里图真彩）",
        }
    }
}

/// 表图 / 里图尺寸不一致时的适配方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// 等比放大并居中裁剪，铺满输出画布（不拉伸变形）。
    Cover,
    /// 直接拉伸到输出尺寸。
    Stretch,
}

impl Fit {
    pub fn label(self) -> &'static str {
        match self {
            Fit::Cover => "覆盖裁剪（不变形）",
            Fit::Stretch => "拉伸铺满",
        }
    }
}

/// 输出尺寸以哪张图为准。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeBase {
    Surface,
    Hidden,
}

impl SizeBase {
    pub fn label(self) -> &'static str {
        match self {
            SizeBase::Surface => "表图",
            SizeBase::Hidden => "里图",
        }
    }
}

/// 生成参数。
#[derive(Debug, Clone)]
pub struct Options {
    pub mode: Mode,
    /// 分离阈值 T（0..=255）。越小 → 白底表图越清晰；越大 → 黑底里图越清晰。
    pub threshold: u8,
    pub fit: Fit,
    pub size_base: SizeBase,
    /// 输出最大边长，0 表示保持基准图原始尺寸。
    pub max_side: u32,
    /// 生成前自动拉伸两张图的对比度（按亮度 0.5% / 99.5% 分位）。
    pub auto_contrast: bool,
    /// 有序抖动（8×8 Bayer），减少渐变色带。
    pub dither: bool,
    /// 彩色模式下共享色度的保留比例（0.0..=1.0，默认 1.0）。
    ///
    /// 白底和黑底的色度是同一份，这个旋钮就是「表图鲜艳 ↔ 黑底干净」的连续取舍：
    /// 1.0 = 表图最艳（黑底暗处也带同量色度影子）；调低到 0 = 两张都无彩，黑底完全干净。
    /// 对 `Gray` / `ColorHidden` 无效（后者的黑底颜色是精确还原的）。
    pub chroma_keep: f32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: Mode::ColorSurface,
            threshold: 128,
            fit: Fit::Cover,
            size_base: SizeBase::Surface,
            max_side: 0,
            auto_contrast: true,
            dither: true,
            chroma_keep: 1.0,
        }
    }
}

/// 生成结果的统计信息。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    pub width: u32,
    pub height: u32,
    pub alpha_min: u8,
    pub alpha_max: u8,
    pub alpha_mean: f32,
    /// 完全透明（α = 0）的像素数。
    pub transparent_pixels: u64,
    /// 完全不透明（α = 255）的像素数。
    pub opaque_pixels: u64,
}

/// 生成结果。
#[derive(Debug, Clone)]
pub struct Generated {
    pub image: RgbaImage,
    pub stats: Stats,
}

/// 8×8 Bayer 有序抖动矩阵（值 0..63）。
const BAYER8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// 按最大边长约束计算输出尺寸（只缩小不放大）。
pub fn output_dimensions(base_w: u32, base_h: u32, max_side: u32) -> (u32, u32) {
    if max_side == 0 || base_w.max(base_h) <= max_side {
        return (base_w.max(1), base_h.max(1));
    }
    let scale = max_side as f64 / base_w.max(base_h) as f64;
    let w = ((base_w as f64 * scale).round() as u32).max(1);
    let h = ((base_h as f64 * scale).round() as u32).max(1);
    (w, h)
}

/// 把图片适配到目标尺寸。
pub fn fit_image(img: &RgbImage, w: u32, h: u32, fit: Fit) -> RgbImage {
    if img.width() == w && img.height() == h {
        return img.clone();
    }
    match fit {
        Fit::Stretch => image::imageops::resize(img, w, h, FilterType::Lanczos3),
        Fit::Cover => {
            let img_ratio = img.width() as f64 / img.height() as f64;
            let target_ratio = w as f64 / h as f64;
            let (cw, ch) = if img_ratio > target_ratio {
                // 原图更宽：裁左右
                let cw = ((img.height() as f64 * target_ratio).round() as u32).clamp(1, img.width());
                (cw, img.height())
            } else {
                // 原图更高：裁上下
                let ch = ((img.width() as f64 / target_ratio).round() as u32).clamp(1, img.height());
                (img.width(), ch)
            };
            let x = (img.width() - cw) / 2;
            let y = (img.height() - ch) / 2;
            let cropped = image::imageops::crop_imm(img, x, y, cw, ch).to_image();
            image::imageops::resize(&cropped, w, h, FilterType::Lanczos3)
        }
    }
}

/// Rec.601 整数亮度（0..=255）。
#[inline]
fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((77 * r as u32 + 150 * g as u32 + 29 * b as u32 + 128) >> 8) as u8
}

/// 计算按亮度直方图的自动色阶映射（lo, hi），样本过少或对比度不足时返回 None。
fn auto_level_range(rgb: &[u8]) -> Option<(f32, f32)> {
    let pixels = rgb.len() / 3;
    if pixels < 64 {
        return None;
    }
    let mut hist = [0u64; 256];
    for px in rgb.chunks_exact(3) {
        hist[luma(px[0], px[1], px[2]) as usize] += 1;
    }
    let low_rank = (pixels as f64 * 0.005) as u64;
    let high_rank = pixels as u64 - low_rank;

    let mut cum = 0u64;
    let mut lo = 0usize;
    for (v, &n) in hist.iter().enumerate() {
        cum += n;
        if cum > low_rank {
            lo = v;
            break;
        }
    }
    let mut cum = 0u64;
    let mut hi = 255usize;
    for (v, &n) in hist.iter().enumerate().rev() {
        cum += n;
        if cum > pixels as u64 - high_rank {
            hi = v;
            break;
        }
    }
    if hi > lo + 8 {
        Some((lo as f32, hi as f32))
    } else {
        None
    }
}

/// 按自动色阶拉伸 RGB 缓冲（原地修改）。
fn apply_auto_level(rgb: &mut [u8]) {
    let Some((lo, hi)) = auto_level_range(rgb) else {
        return;
    };
    let inv = 255.0 / (hi - lo);
    for v in rgb.iter_mut() {
        let f = ((*v as f32 - lo) * inv).round().clamp(0.0, 255.0);
        *v = f as u8;
    }
}

/// Bayer 有序抖动噪声，范围约 (-0.5, 0.5)。
#[inline]
fn bayer_noise(x: u32, y: u32, salt: u32) -> f32 {
    let v = BAYER8[(y & 7) as usize][((x + salt * 3) & 7) as usize] as f32;
    (v + 0.5) / 64.0 - 0.5
}

/// 由白底目标值 w、黑底目标值 h（满足 0 <= h <= w <= 255）解出 (C, α)。
#[inline]
fn solve_channel(w: u8, h: u8) -> (u8, u8) {
    let alpha = 255 - (w - h);
    if alpha == 0 {
        // 全透明：白底显示 255（白），黑底显示 0（黑），与 w=255,h=0 完全一致。
        return (0, 0);
    }
    let c = ((h as u32 * 255 + alpha as u32 / 2) / alpha as u32).min(255) as u8;
    (c, alpha)
}

/// 由白底亮度 `lw`、黑底亮度 `yh`（满足 `0 <= yh <= lw <= 255`）与共享色度 `k * ch`
/// 写出 RGBA：`W = lw + k * ch`，`H = yh + k * ch`，两者的差恒为同一个灰度 `lw - yh`。
#[inline]
fn emit_color(o: &mut [u8], lw: f32, yh: f32, ch: [f32; 3], k: f32) {
    let alpha = (255.0 - (lw - yh)).round().clamp(0.0, 255.0) as u8;
    if alpha == 0 {
        // 全透明：白底 255 / 黑底 0，与 lw=255, yh=0 一致。
        o[0] = 0;
        o[1] = 0;
        o[2] = 0;
        o[3] = 0;
        return;
    }
    let af = alpha as f32;
    for c in 0..3 {
        let h = (yh + k * ch[c]).clamp(0.0, 255.0);
        o[c] = (h * 255.0 / af).round().clamp(0.0, 255.0) as u8;
    }
    o[3] = alpha;
}

/// 生成幻影坦克 RGBA 图。
///
/// `surface` 为白底（浅色背景）上看到的表图，`hidden` 为黑底（深色背景）上看到的里图。
pub fn generate(surface: &RgbImage, hidden: &RgbImage, opts: &Options) -> Result<Generated> {
    if surface.width() == 0 || surface.height() == 0 || hidden.width() == 0 || hidden.height() == 0 {
        bail!("输入图片尺寸为空");
    }

    let base = match opts.size_base {
        SizeBase::Surface => surface,
        SizeBase::Hidden => hidden,
    };
    let (out_w, out_h) = output_dimensions(base.width(), base.height(), opts.max_side);

    // 基准图直接拉伸到输出尺寸（宽高比至多差 1px 舍入）；另一张按 fit 适配。
    let (surface_img, hidden_img) = match opts.size_base {
        SizeBase::Surface => (
            fit_image(surface, out_w, out_h, Fit::Stretch),
            fit_image(hidden, out_w, out_h, opts.fit),
        ),
        SizeBase::Hidden => (
            fit_image(surface, out_w, out_h, opts.fit),
            fit_image(hidden, out_w, out_h, Fit::Stretch),
        ),
    };

    let mut s_rgb = surface_img.into_raw();
    let mut h_rgb = hidden_img.into_raw();
    if opts.auto_contrast {
        apply_auto_level(&mut s_rgb);
        apply_auto_level(&mut h_rgb);
    }

    let w = out_w as usize;
    let h = out_h as usize;
    let t = opts.threshold as f32;

    let mut buf = vec![0u8; w * h * 4];

    match opts.mode {
        Mode::Gray => {
            let s_luma: Vec<u8> = s_rgb
                .chunks_exact(3)
                .map(|p| luma(p[0], p[1], p[2]))
                .collect();
            let h_luma: Vec<u8> = h_rgb
                .chunks_exact(3)
                .map(|p| luma(p[0], p[1], p[2]))
                .collect();

            buf.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                for x in 0..w {
                    let idx = y * w + x;
                    let s = s_luma[idx] as f32;
                    let hh = h_luma[idx] as f32;
                    let mut wf = t + (255.0 - t) * s / 255.0;
                    let mut hf = t * hh / 255.0;
                    if opts.dither {
                        let xx = x as u32;
                        let yy = y as u32;
                        wf += bayer_noise(xx, yy, 0);
                        hf += bayer_noise(xx, yy, 1);
                    }
                    let wv = wf.round().clamp(t, 255.0) as u8;
                    let hv = hf.round().clamp(0.0, t) as u8;
                    let (c, a) = solve_channel(wv, hv);
                    let o = &mut row[x * 4..x * 4 + 4];
                    o[0] = c;
                    o[1] = c;
                    o[2] = c;
                    o[3] = a;
                }
            });
        }
        Mode::ColorSurface => {
            // 表图真彩：白底 = 表图（亮度抬到 [T,255]，色相不变、饱和度尽量保留）；
            // 黑底 = 里图明暗 + 同一份表图色度。黑底亮度下限不再固定为 F，而是逐像素取其
            // 「刚好托住所保留色度」的最小值 yh_min = k * m_neg（最深的通道恰好落到 0），
            // 这样黑底暗处不会再多垫一层灰，色度影子亮度已是理论下限。
            let keep = opts.chroma_keep.clamp(0.0, 1.0);
            buf.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                for x in 0..w {
                    let idx = (y * w + x) * 3;
                    let sp = &s_rgb[idx..idx + 3];
                    let hp = &h_rgb[idx..idx + 3];
                    let ys = luma(sp[0], sp[1], sp[2]) as f32;
                    let ch = [sp[0] as f32 - ys, sp[1] as f32 - ys, sp[2] as f32 - ys];
                    let min_s = sp[0].min(sp[1]).min(sp[2]) as f32;
                    let max_s = sp[0].max(sp[1]).max(sp[2]) as f32;
                    let m_neg = ys - min_s; // 最深的通道（负色度幅度）
                    let m_pos = max_s - ys; // 最亮的通道（正色度幅度）

                    let mut lw = t + (255.0 - t) * ys / 255.0;
                    let mut v = hp.iter().copied().max().unwrap_or(0) as f32 / 255.0;
                    if opts.dither {
                        let xx = x as u32;
                        let yy = y as u32;
                        lw += bayer_noise(xx, yy, 0);
                        v = ((v * 255.0 + bayer_noise(xx, yy, 1)) / 255.0).clamp(0.0, 1.0);
                    }
                    let lw = lw.clamp(t, 255.0);

                    // k：共享色度最多能保留的比例；白底不溢出 255、黑底留得下色度各给出上界。
                    let mut k = 1.0f32;
                    if m_pos > 1e-4 {
                        k = k.min((255.0 - lw) / m_pos);
                    }
                    if m_neg > 1e-4 {
                        k = k.min(t / m_neg);
                    }
                    let k = (k * keep).clamp(0.0, 1.0);
                    let yh_min = k * m_neg;
                    let yh = yh_min + v * (lw - yh_min);
                    emit_color(&mut row[x * 4..x * 4 + 4], lw, yh, ch, k);
                }
            });
        }
        Mode::ColorBalance => {
            // 均衡：两张都是彩图时用。共享色度 = 表图色度 + 里图按亮度分走的一部分
            // （β = 0.5 * v：里图越亮分得越多、最多一半；里图暗处色度全归表图）。
            // 亮度分配与表图真彩相同 → 白底 ≈ 表图提亮、黑底 ≈ 里图明暗，两边都保住一部分本色。
            let keep = opts.chroma_keep.clamp(0.0, 1.0);
            buf.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                for x in 0..w {
                    let idx = (y * w + x) * 3;
                    let sp = &s_rgb[idx..idx + 3];
                    let hp = &h_rgb[idx..idx + 3];
                    let ys = luma(sp[0], sp[1], sp[2]) as f32;
                    let yh_src = luma(hp[0], hp[1], hp[2]) as f32;

                    let mut lw = t + (255.0 - t) * ys / 255.0;
                    let mut v = hp.iter().copied().max().unwrap_or(0) as f32 / 255.0;
                    if opts.dither {
                        let xx = x as u32;
                        let yy = y as u32;
                        lw += bayer_noise(xx, yy, 0);
                        v = ((v * 255.0 + bayer_noise(xx, yy, 1)) / 255.0).clamp(0.0, 1.0);
                    }
                    let lw = lw.clamp(t, 255.0);

                    let beta = 0.5 * v;
                    let mut c = [0.0f32; 3];
                    for i in 0..3 {
                        let chs = sp[i] as f32 - ys;
                        let chh = hp[i] as f32 - yh_src;
                        c[i] = (1.0 - beta) * chs + beta * chh;
                    }
                    let c_pos = c[0].max(c[1]).max(c[2]);
                    let c_neg = c[0].min(c[1]).min(c[2]);

                    let mut k = 1.0f32;
                    if c_pos > 1e-4 {
                        k = k.min((255.0 - lw) / c_pos);
                    }
                    if c_neg < -1e-4 {
                        k = k.min(t / -c_neg);
                    }
                    let k = (k * keep).clamp(0.0, 1.0);
                    let yh_min = k * (-c_neg).max(0.0);
                    let yh = yh_min + v * (lw - yh_min);
                    emit_color(&mut row[x * 4..x * 4 + 4], lw, yh, c, k);
                }
            });
        }
        Mode::ColorHidden => {
            buf.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                for x in 0..w {
                    let idx = (y * w + x) * 3;
                    let sp = &s_rgb[idx..idx + 3];
                    let hp = &h_rgb[idx..idx + 3];
                    let mut ws = [0u8; 3];
                    let mut hs = [0u8; 3];
                    for c in 0..3 {
                        let mut wf = t + (255.0 - t) * sp[c] as f32 / 255.0;
                        let mut hf = t * hp[c] as f32 / 255.0;
                        if opts.dither {
                            let xx = x as u32;
                            let yy = y as u32;
                            wf += bayer_noise(xx, yy, c as u32);
                            hf += bayer_noise(xx, yy, c as u32 + 3);
                        }
                        ws[c] = wf.round().clamp(t, 255.0) as u8;
                        hs[c] = hf.round().clamp(0.0, t) as u8;
                    }
                    let max_diff = (0..3).map(|c| ws[c] - hs[c]).max().unwrap_or(0);
                    let max_h = *hs.iter().max().unwrap_or(&0);
                    // 单通道 α 必须同时满足三个通道：d 取最大通道差，且保证 C <= 255。
                    let d = max_diff.min(255 - max_h);
                    let alpha = 255 - d;
                    let o = &mut row[x * 4..x * 4 + 4];
                    if alpha == 0 {
                        o[0] = 0;
                        o[1] = 0;
                        o[2] = 0;
                        o[3] = 0;
                    } else {
                        for c in 0..3 {
                            let cc = ((hs[c] as u32 * 255 + alpha as u32 / 2) / alpha as u32)
                                .min(255) as u8;
                            o[c] = cc;
                        }
                        o[3] = alpha;
                    }
                }
            });
        }
    }

    let image = RgbaImage::from_raw(out_w, out_h, buf)
        .ok_or_else(|| anyhow::anyhow!("构造输出图失败"))?;
    let stats = analyze(&image);
    Ok(Generated { image, stats })
}

/// 统计 alpha 分布。
pub fn analyze(img: &RgbaImage) -> Stats {
    let (w, h) = img.dimensions();
    let mut alpha_min = 255u8;
    let mut alpha_max = 0u8;
    let mut alpha_sum = 0u64;
    let mut transparent = 0u64;
    let mut opaque = 0u64;
    let raw = img.as_raw();
    for px in raw.chunks_exact(4) {
        let a = px[3];
        alpha_min = alpha_min.min(a);
        alpha_max = alpha_max.max(a);
        alpha_sum += a as u64;
        if a == 0 {
            transparent += 1;
        } else if a == 255 {
            opaque += 1;
        }
    }
    let total = (w as u64 * h as u64).max(1);
    Stats {
        width: w,
        height: h,
        alpha_min,
        alpha_max,
        alpha_mean: alpha_sum as f32 / total as f32,
        transparent_pixels: transparent,
        opaque_pixels: opaque,
    }
}

/// 按与看图软件一致的直线 alpha 混合，把 RGBA 图叠到纯色背景上。
pub fn composite_on(rgba: &RgbaImage, bg: [u8; 3]) -> RgbImage {
    let (w, h) = rgba.dimensions();
    let mut out = RgbImage::new(w, h);
    let src = rgba.as_raw();
    let dst = out.as_mut();
    dst.par_chunks_mut(w as usize * 3)
        .zip(src.par_chunks(w as usize * 4))
        .for_each(|(orow, srow)| {
            for (x, opx) in orow.chunks_exact_mut(3).enumerate() {
                let spx = &srow[x * 4..x * 4 + 4];
                let a = spx[3] as u32;
                let inv = 255 - a;
                for c in 0..3 {
                    opx[c] = ((spx[c] as u32 * a + bg[c] as u32 * inv + 127) / 255) as u8;
                }
            }
        });
    out
}

/// 白底合成结果（应该是表图）。
pub fn composite_white(rgba: &RgbaImage) -> RgbImage {
    composite_on(rgba, [255, 255, 255])
}

/// 黑底合成结果（应该是里图）。
pub fn composite_black(rgba: &RgbaImage) -> RgbImage {
    composite_on(rgba, [0, 0, 0])
}

/// 棋盘格合成结果（模拟透明图层在常见看图软件里的样子）。
pub fn composite_checker(rgba: &RgbaImage, cell: u32) -> RgbImage {
    let (w, h) = rgba.dimensions();
    let cell = cell.max(1);
    let mut out = RgbImage::new(w, h);
    let src = rgba.as_raw();
    let dst = out.as_mut();
    dst.par_chunks_mut(w as usize * 3)
        .zip(src.par_chunks(w as usize * 4))
        .enumerate()
        .for_each(|(y, (orow, srow))| {
            for (x, opx) in orow.chunks_exact_mut(3).enumerate() {
                let spx = &srow[x * 4..x * 4 + 4];
                let a = spx[3] as u32;
                let inv = 255 - a;
                let light = ((x as u32 / cell) + (y as u32 / cell)) % 2 == 0;
                let bg: u32 = if light { 246 } else { 204 };
                for c in 0..3 {
                    opx[c] = ((spx[c] as u32 * a + bg * inv + 127) / 255) as u8;
                }
            }
        });
    out
}

/// 只有灰度调色板时也能用的小工具：把 RGB 图转灰度图（测试 / 辅助用）。
pub fn to_luma_image(img: &RgbImage) -> RgbImage {
    let mut out = RgbImage::new(img.width(), img.height());
    for (dst, src) in out.pixels_mut().zip(img.pixels()) {
        let l = luma(src.0[0], src.0[1], src.0[2]);
        *dst = Rgb([l, l, l]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 生成一张带渐变和条纹的测试图（模拟照片的亮度分布）。
    fn pattern(w: u32, h: u32, seed: f32) -> RgbImage {
        let mut img = RgbImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let fx = x as f32 / w.max(1) as f32;
            let fy = y as f32 / h.max(1) as f32;
            let v = 0.5 + 0.35 * ((fx * 6.0 + seed).sin() * (fy * 5.0 + seed * 2.0).cos())
                + 0.15 * ((fx + fy) * 3.0 + seed).sin();
            let l = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            *px = Rgb([l, l, l]);
        }
        img
    }

    fn pattern_color(w: u32, h: u32, seed: f32) -> RgbImage {
        let mut img = RgbImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let fx = x as f32 / w.max(1) as f32;
            let fy = y as f32 / h.max(1) as f32;
            let r = (0.5 + 0.5 * (fx * 5.0 + seed).sin()).clamp(0.0, 1.0);
            let g = (0.5 + 0.5 * (fy * 4.0 + seed).cos()).clamp(0.0, 1.0);
            let b = (0.5 + 0.5 * ((fx + fy) * 3.0 + seed).sin()).clamp(0.0, 1.0);
            *px = Rgb([
                (r * 255.0).round() as u8,
                (g * 255.0).round() as u8,
                (b * 255.0).round() as u8,
            ]);
        }
        img
    }

    #[test]
    fn gray_mode_exactly_reconstructs_both_images() {
        let s = pattern(97, 71, 0.3);
        let h = pattern(64, 48, 1.7);
        let opts = Options {
            mode: Mode::Gray,
            auto_contrast: false,
            dither: false,
            ..Options::default()
        };
        let g = generate(&s, &h, &opts).unwrap();
        let white = composite_white(&g.image);
        let black = composite_black(&g.image);
        let t = opts.threshold as f32;

        let s_fit = fit_image(&s, g.image.width(), g.image.height(), Fit::Stretch);
        let h_fit = fit_image(&h, g.image.width(), g.image.height(), Fit::Cover);
        for y in 0..g.image.height() {
            for x in 0..g.image.width() {
                let sp = s_fit.get_pixel(x, y).0;
                let hp = h_fit.get_pixel(x, y).0;
                let s_l = luma(sp[0], sp[1], sp[2]) as f32;
                let h_l = luma(hp[0], hp[1], hp[2]) as f32;
                let want_w = t + (255.0 - t) * s_l / 255.0;
                let want_h = t * h_l / 255.0;
                let got_w = white.get_pixel(x, y).0[0] as f32;
                let got_h = black.get_pixel(x, y).0[0] as f32;
                assert!(
                    (got_w - want_w).abs() <= 1.5,
                    "white mismatch at ({x},{y}): got {got_w}, want {want_w}"
                );
                assert!(
                    (got_h - want_h).abs() <= 1.5,
                    "black mismatch at ({x},{y}): got {got_h}, want {want_h}"
                );
            }
        }
    }

    #[test]
    fn gray_mode_with_dither_and_auto_contrast_still_closes() {
        let s = pattern(120, 90, 0.0);
        let h = pattern(120, 90, 2.2);
        let opts = Options {
            mode: Mode::Gray,
            ..Options::default() // auto_contrast + dither 都开
        };
        let g = generate(&s, &h, &opts).unwrap();
        let white = composite_white(&g.image);
        let black = composite_black(&g.image);
        let t = opts.threshold as f32;

        let mut s_adj = s.into_raw();
        let mut h_adj = h.into_raw();
        apply_auto_level(&mut s_adj);
        apply_auto_level(&mut h_adj);
        for (i, (wp, bp)) in white.pixels().zip(black.pixels()).enumerate() {
            let s_l = luma(s_adj[i * 3], s_adj[i * 3 + 1], s_adj[i * 3 + 2]) as f32;
            let h_l = luma(h_adj[i * 3], h_adj[i * 3 + 1], h_adj[i * 3 + 2]) as f32;
            let want_w = t + (255.0 - t) * s_l / 255.0;
            let want_h = t * h_l / 255.0;
            assert!((wp.0[0] as f32 - want_w).abs() <= 1.5);
            assert!((bp.0[0] as f32 - want_h).abs() <= 1.5);
        }
    }

    #[test]
    fn color_mode_hidden_exact_and_white_equals_black_plus_alpha_gap() {
        let s = pattern_color(80, 60, 0.2);
        let h = pattern_color(50, 50, 1.1);
        let opts = Options {
            mode: Mode::ColorHidden,
            auto_contrast: false,
            dither: false,
            ..Options::default()
        };
        let g = generate(&s, &h, &opts).unwrap();
        let white = composite_white(&g.image);
        let black = composite_black(&g.image);

        let h_fit = fit_image(&h, g.image.width(), g.image.height(), Fit::Cover);
        for y in 0..g.image.height() {
            for x in 0..g.image.width() {
                let hp = h_fit.get_pixel(x, y).0;
                let wp = white.get_pixel(x, y).0;
                let bp = black.get_pixel(x, y).0;
                // 灰度差 d = 255 - α，白底结果恒等于「黑底结果 + d」
                let d = (255 - g.image.get_pixel(x, y).0[3]) as f32;
                for c in 0..3 {
                    let want_h = t_mul(hp[c]);
                    assert!(
                        (bp[c] as f32 - want_h).abs() <= 1.5,
                        "black channel mismatch: got {}, want {want_h}",
                        bp[c]
                    );
                    assert!(
                        (wp[c] as f32 - (want_h + d)).abs() <= 2.0,
                        "white should equal black + gap: got {}, want {}",
                        wp[c],
                        want_h + d
                    );
                }
            }
        }
    }

    #[test]
    fn color_mode_grayscale_hidden_keeps_surface_brightness() {
        // 里图是灰度图时，彩色模式总能精确适配：白底表图不会比目标更暗
        let s = pattern_color(64, 64, 0.9);
        let h = pattern(64, 64, 1.4);
        let opts = Options {
            mode: Mode::ColorHidden,
            auto_contrast: false,
            dither: false,
            ..Options::default()
        };
        let g = generate(&s, &h, &opts).unwrap();
        let white = composite_white(&g.image);
        for y in 0..g.image.height() {
            for x in 0..g.image.width() {
                let sp = s.get_pixel(x, y).0;
                let wp = white.get_pixel(x, y).0;
                for c in 0..3 {
                    let want_w = 128.0 + 127.0 * sp[c] as f32 / 255.0;
                    assert!(
                        wp[c] as f32 + 1.5 >= want_w,
                        "white should not be darker than target: {} < {want_w}",
                        wp[c]
                    );
                }
            }
        }
    }

    fn t_mul(v: u8) -> f32 {
        128.0 * v as f32 / 255.0
    }

    /// 表图真彩：白底按「提亮保色相 + 受限彩度」公式还原；黑底 = 里图明暗 + 同一份色度，
    /// 且里图纯黑处黑底亮度的下限刚好托住色度（最深的通道落到 0，没有额外的灰色地板）。
    #[test]
    fn color_surface_keeps_surface_hue_and_hidden_shading() {
        let s = pattern_color(64, 64, 0.6);
        let mut h = RgbImage::new(64, 64);
        for (x, _y, px) in h.enumerate_pixels_mut() {
            let v = if x < 32 { 0u8 } else { 255u8 };
            *px = Rgb([v, v, v]);
        }
        let opts = Options {
            mode: Mode::ColorSurface,
            auto_contrast: false,
            dither: false,
            ..Options::default()
        };
        let g = generate(&s, &h, &opts).unwrap();
        let white = composite_white(&g.image);
        let black = composite_black(&g.image);
        let t = opts.threshold as f32;

        for y in 0..64 {
            for x in 0..64 {
                let sp = s.get_pixel(x, y).0;
                let wp = white.get_pixel(x, y).0;
                let bp = black.get_pixel(x, y).0;
                let ys = luma(sp[0], sp[1], sp[2]) as f32;
                let min_s = sp[0].min(sp[1]).min(sp[2]) as f32;
                let max_s = sp[0].max(sp[1]).max(sp[2]) as f32;
                let m_neg = ys - min_s;
                let m_pos = max_s - ys;
                let lw = t + (255.0 - t) * ys / 255.0;
                let mut k = 1.0f32;
                if m_pos > 1e-4 {
                    k = k.min((255.0 - lw) / m_pos);
                }
                if m_neg > 1e-4 {
                    k = k.min(t / m_neg);
                }
                let yh_min = k * m_neg;
                let yh = if x < 32 { yh_min } else { lw };

                for c in 0..3 {
                    let want_w = lw + k * (sp[c] as f32 - ys);
                    let want_b = yh + k * (sp[c] as f32 - ys);
                    assert!(
                        (wp[c] as f32 - want_w).abs() <= 2.5,
                        "white c{c} at ({x},{y}): got {}, want {want_w}",
                        wp[c]
                    );
                    assert!(
                        (bp[c] as f32 - want_b).abs() <= 2.5,
                        "black c{c} at ({x},{y}): got {}, want {want_b}",
                        bp[c]
                    );
                }
                // 表图原本够鲜艳、且彩度没被压到极低时，白底结果不能是纯灰。
                if max_s - min_s > 24.0 && k > 0.2 {
                    let spread_w = (wp[0].max(wp[1]).max(wp[2]) - wp[0].min(wp[1]).min(wp[2])) as f32;
                    assert!(spread_w > 4.0, "white lost all color at ({x},{y})");
                }
                // 里图纯黑处（左半）：黑底最深的通道应落到 0 附近——没有固定灰底。
                if x < 32 {
                    let deepest = bp[0].min(bp[1]).min(bp[2]);
                    assert!(deepest <= 6, "ghost got a gray floor at ({x},{y}): {bp:?}");
                }
            }
        }
        let mean_luma = |img: &RgbImage, x0: u32| -> f32 {
            let mut sum = 0.0;
            let mut n = 0.0;
            for y in 0..64 {
                for x in x0..x0 + 32 {
                    let p = img.get_pixel(x, y).0;
                    sum += luma(p[0], p[1], p[2]) as f32;
                    n += 1.0;
                }
            }
            sum / n
        };
        assert!(
            mean_luma(&black, 32) - mean_luma(&black, 0) > 30.0,
            "hidden (white right / black left) contrast too low on black background"
        );
    }

    /// 表图是灰度图时，表图真彩模式退化为纯灰度：白底/黑底都无偏色，黑底亮度 = v * Y_W。
    #[test]
    fn color_surface_with_gray_surface_stays_gray() {
        let s = pattern(48, 48, 0.4);
        let h = pattern(48, 48, 1.3);
        let opts = Options {
            mode: Mode::ColorSurface,
            auto_contrast: false,
            dither: false,
            ..Options::default()
        };
        let g = generate(&s, &h, &opts).unwrap();
        let white = composite_white(&g.image);
        let black = composite_black(&g.image);
        let t = opts.threshold as f32;
        for y in 0..48 {
            for x in 0..48 {
                let wp = white.get_pixel(x, y).0;
                let bp = black.get_pixel(x, y).0;
                assert!(wp[0] == wp[1] && wp[1] == wp[2], "white tinted: {wp:?}");
                assert!(bp[0] == bp[1] && bp[1] == bp[2], "black tinted: {bp:?}");
                let ys = luma(s.get_pixel(x, y).0[0], s.get_pixel(x, y).0[1], s.get_pixel(x, y).0[2]) as f32;
                let hh = luma(h.get_pixel(x, y).0[0], h.get_pixel(x, y).0[1], h.get_pixel(x, y).0[2]) as f32;
                let lw = t + (255.0 - t) * ys / 255.0;
                let want_w = lw;
                let want_b = (hh / 255.0) * lw;
                assert!((wp[0] as f32 - want_w).abs() <= 1.5, "white {wp:?}, want {want_w}");
                assert!((bp[0] as f32 - want_b).abs() <= 1.5, "black {bp:?}, want {want_b}");
                assert!(bp[0] as f32 >= -0.5 && bp[0] as f32 <= 255.0);
            }
        }
    }

    /// chroma_keep：调低 → 两侧色度按比例同步变淡（黑底更干净）；调到 0 → 两张都变纯灰，
    /// 但里图的明暗对比仍然保留。
    #[test]
    fn color_surface_chroma_keep_trades_color_for_clean_hidden() {
        let s = pattern_color(64, 64, 0.6);
        let mut h = RgbImage::new(64, 64);
        for (x, _y, px) in h.enumerate_pixels_mut() {
            let v = if x < 32 { 0u8 } else { 255u8 };
            *px = Rgb([v, v, v]);
        }
        let run = |keep: f32| {
            let opts = Options {
                mode: Mode::ColorSurface,
                auto_contrast: false,
                dither: false,
                chroma_keep: keep,
                ..Options::default()
            };
            let g = generate(&s, &h, &opts).unwrap();
            (composite_white(&g.image), composite_black(&g.image))
        };
        let spread = |p: [u8; 3]| (p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2])) as f32;
        let mean_luma = |img: &RgbImage, x0: u32| -> f32 {
            let mut sum = 0.0;
            let mut n = 0.0;
            for y in 0..64 {
                for x in x0..x0 + 32 {
                    let p = img.get_pixel(x, y).0;
                    sum += luma(p[0], p[1], p[2]) as f32;
                    n += 1.0;
                }
            }
            sum / n
        };
        let (w1, b1) = run(1.0);
        let (wh, bh) = run(0.5);
        let (w0, b0) = run(0.0);
        for y in 0..64 {
            for x in 0..64 {
                let s1 = spread(w1.get_pixel(x, y).0);
                let sh = spread(wh.get_pixel(x, y).0);
                assert!(
                    (sh - 0.5 * s1).abs() <= 4.0,
                    "keep=0.5 should halve white chroma at ({x},{y}): {sh} vs {s1}"
                );
                let p0 = w0.get_pixel(x, y).0;
                assert!(p0[0] == p0[1] && p0[1] == p0[2], "keep=0 white tinted: {p0:?}");
                let p0b = b0.get_pixel(x, y).0;
                assert!(p0b[0] == p0b[1] && p0b[1] == p0b[2], "keep=0 black tinted: {p0b:?}");
            }
        }
        // keep 调低后里图明暗对比仍在（黑底右半亮、左半暗）
        for img in [&b1, &bh, &b0] {
            assert!(mean_luma(img, 32) - mean_luma(img, 0) > 30.0);
        }
        // keep 越低，黑底暗区（里图纯黑处）的平均亮度越低（鬼影越暗、越干净）
        for (hi, lo) in [(&b1, &bh), (&bh, &b0)] {
            assert!(mean_luma(lo, 0) < mean_luma(hi, 0) + 0.5);
        }
    }

    /// 均衡模式：里图暗处色度全归表图（与表图真彩完全一致）；里图亮且带彩处，黑底能分到
    /// 里图自己的颜色（红块在黑底上明显偏红）。
    #[test]
    fn color_balance_lets_hidden_keep_some_own_color() {
        let s = pattern_color(64, 64, 0.3);
        let mut h = RgbImage::new(64, 64);
        for (x, _y, px) in h.enumerate_pixels_mut() {
            // 左半：纯黑（无彩）；右半：饱和红（有彩、够亮）
            *px = if x < 32 { Rgb([0, 0, 0]) } else { Rgb([255, 0, 0]) };
        }
        let base = Options {
            auto_contrast: false,
            dither: false,
            ..Options::default()
        };
        let g_bal = generate(
            &s,
            &h,
            &Options {
                mode: Mode::ColorBalance,
                ..base.clone()
            },
        )
        .unwrap();
        let g_sur = generate(
            &s,
            &h,
            &Options {
                mode: Mode::ColorSurface,
                ..base.clone()
            },
        )
        .unwrap();
        let bw = composite_white(&g_bal.image);
        let bb = composite_black(&g_bal.image);
        let sw = composite_white(&g_sur.image);
        let sb = composite_black(&g_sur.image);

        // 左半（里图纯黑、v=0）：均衡 == 表图真彩
        for y in 0..64 {
            for x in 0..32 {
                let (a, b) = (bw.get_pixel(x, y).0, sw.get_pixel(x, y).0);
                let (c, d) = (bb.get_pixel(x, y).0, sb.get_pixel(x, y).0);
                for i in 0..3 {
                    assert!((a[i] as i32 - b[i] as i32).abs() <= 1, "white L mismatch: {a:?} vs {b:?}");
                    assert!((c[i] as i32 - d[i] as i32).abs() <= 1, "black L mismatch: {c:?} vs {d:?}");
                }
            }
        }
        // 右半（里图亮红）：黑底明显偏红（里图自己的色相被分走一半）
        let mut sum_r = 0i64;
        let mut sum_g = 0i64;
        let mut sum_b = 0i64;
        let mut lum_hi = 0f32;
        let mut lum_lo = 0f32;
        for y in 0..64 {
            for x in 0..64 {
                let p = bb.get_pixel(x, y).0;
                if x >= 32 {
                    sum_r += p[0] as i64;
                    sum_g += p[1] as i64;
                    sum_b += p[2] as i64;
                    lum_hi += luma(p[0], p[1], p[2]) as f32;
                } else {
                    lum_lo += luma(p[0], p[1], p[2]) as f32;
                }
            }
        }
        let n = 32.0 * 64.0;
        assert!(
            (sum_r as f32 / n) - (sum_b as f32 / n) > 40.0,
            "balanced black view should keep hidden red: r={} g={} b={}",
            sum_r as f32 / n,
            sum_g as f32 / n,
            sum_b as f32 / n
        );
        assert!(lum_hi / n - lum_lo / n > 20.0, "hidden luma contrast lost");
    }

    /// 默认参数就是表图真彩模式（用户不改任何选项也能得到彩色表图）。
    #[test]
    fn default_options_use_color_surface_mode() {
        assert_eq!(Options::default().mode, Mode::ColorSurface);
    }

    #[test]
    fn alpha_consistent_and_stats_sane() {
        let s = pattern(64, 64, 0.5);
        let h = pattern(64, 64, 1.5);
        let g = generate(&s, &h, &Options::default()).unwrap();
        assert_eq!(g.stats.width, 64);
        assert_eq!(g.stats.height, 64);
        assert!(g.stats.alpha_min <= g.stats.alpha_max);
        assert!(g.stats.alpha_mean > 0.0 && g.stats.alpha_mean <= 255.0);
        // 纯黑 / 纯白像素在灰度默认参数下应能被完全还原
        let mut s2 = RgbImage::new(2, 1);
        s2.put_pixel(0, 0, Rgb([255, 255, 255]));
        s2.put_pixel(1, 0, Rgb([0, 0, 0]));
        let mut h2 = RgbImage::new(2, 1);
        h2.put_pixel(0, 0, Rgb([0, 0, 0]));
        h2.put_pixel(1, 0, Rgb([0, 0, 0]));
        let gray_opts = Options {
            mode: Mode::Gray,
            ..Options::default()
        };
        let g2 = generate(&s2, &h2, &gray_opts).unwrap();
        assert_eq!(composite_white(&g2.image).get_pixel(0, 0).0[0], 255);
        assert_eq!(composite_black(&g2.image).get_pixel(0, 0).0[0], 0);
        assert_eq!(g2.image.get_pixel(0, 0).0[3], 0);
    }

    #[test]
    fn dimensions_follow_base_and_max_side() {
        let s = pattern(200, 100, 0.0);
        let h = pattern(100, 200, 1.0);
        let opts = Options {
            max_side: 50,
            auto_contrast: false,
            dither: false,
            ..Options::default()
        };
        let g = generate(&s, &h, &opts).unwrap();
        assert_eq!((g.image.width(), g.image.height()), (50, 25));

        let opts_hidden = Options {
            size_base: SizeBase::Hidden,
            max_side: 50,
            ..opts.clone()
        };
        let g = generate(&s, &h, &opts_hidden).unwrap();
        assert_eq!((g.image.width(), g.image.height()), (25, 50));
    }

    #[test]
    fn png_roundtrip_preserves_phantom_effect() {
        let s = pattern(48, 48, 0.1);
        let h = pattern(48, 48, 2.0);
        let g = generate(&s, &h, &Options::default()).unwrap();

        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-out");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("roundtrip.png");
        g.image.save(&path).unwrap();

        let loaded = image::open(&path).unwrap().to_rgba8();
        assert_eq!(loaded.dimensions(), g.image.dimensions());

        let white_before = composite_white(&g.image);
        let white_after = composite_white(&loaded);
        let black_before = composite_black(&g.image);
        let black_after = composite_black(&loaded);
        assert_eq!(white_before.as_raw(), white_after.as_raw());
        assert_eq!(black_before.as_raw(), black_after.as_raw());
    }
}