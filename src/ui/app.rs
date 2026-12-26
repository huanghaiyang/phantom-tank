//! 主界面：左侧选图与参数，右侧三栏实时预览（白底 / 黑底 / 透明棋盘格）。

use crate::ui::theme;
use eframe::egui::load::SizedTexture;
use eframe::egui::{
    self, Align2, Color32, Context, Frame, Margin, Rect, Sense, Stroke, StrokeKind, TextureId, Ui,
    Vec2,
};
use image::RgbImage;
use phantom_tank::io::{load_rgb, save_rgb_png, save_rgba_png};
use phantom_tank::phantom::{self, Fit, Mode, Options, SizeBase};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 实时预览时两张输入图缩到的最长边。
const PREVIEW_MAX_SIDE: u32 = 960;
/// 左侧卡片缩略图的最长边。
const THUMB_MAX_SIDE: u32 = 96;
/// 支持的图片扩展名。
const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif"];

/// 大图预览用的高清合成纹理最长边上限（原图更大时按此上限缩小）。
const HD_MAX_SIDE: u32 = 2048;
/// 大图预览的缩放范围（相对「适应窗口」的倍数）。
const ZOOM_MIN: f32 = 0.2;
const ZOOM_MAX: f32 = 24.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Surface,
    Hidden,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotAction {
    None,
    Pick,
    Clear,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreviewKind {
    White,
    Black,
    Checker,
}

/// 一张已加载的输入图。
struct InputImage {
    path: PathBuf,
    /// 原始分辨率（保存时使用）。
    full: RgbImage,
    /// 预览用的小图（最长边不超过 PREVIEW_MAX_SIDE）。
    small: RgbImage,
    thumb: egui::TextureHandle,
    size_bytes: u64,
}

/// 左侧卡片渲染需要的展示信息（与 self 解耦，避免借用冲突）。
struct SlotInfo {
    thumb_id: TextureId,
    thumb_size: Vec2,
    name: String,
    meta: String,
    path_text: String,
}

/// 生成预览所需的三张纹理。
struct Preview {
    white: egui::TextureHandle,
    black: egui::TextureHandle,
    checker: egui::TextureHandle,
    width: u32,
    height: u32,
    alpha_mean: f32,
}

/// 大图预览用的高清合成纹理（首次打开浮层时按需生成）。
struct HdPreview {
    white: egui::TextureHandle,
    black: egui::TextureHandle,
    checker: egui::TextureHandle,
    width: u32,
    height: u32,
}

/// 打开大图预览浮层时的初始视图。
#[derive(Clone, Copy, PartialEq, Eq)]
enum ZoomOpen {
    /// 左白底 / 右黑底，左右拖动分隔圆钮对比
    Compare,
    /// 只看某一种合成
    Kind(PreviewKind),
}

/// 大图预览里正在拖动的对象。
#[derive(Clone, Copy, PartialEq, Eq)]
enum ZoomDrag {
    Pan,
    Split,
}

/// 大图预览浮层的视图状态。
struct ZoomView {
    /// None = 对比模式（白底 | 黑底）；Some(kind) = 单看某一种
    kind: Option<PreviewKind>,
    /// 相对「适应窗口」的缩放倍数（1.0 = 适应）
    zoom: f32,
    /// 相对画布中心的平移量（屏幕像素）
    pan: Vec2,
    /// 对比分隔线位置（0..1，占画布宽度）
    split: f32,
    drag: Option<ZoomDrag>,
}

/// 会触发预览重算的参数快照。
#[derive(Clone, Copy, PartialEq, Eq)]
struct ParamSnap {
    mode: Mode,
    threshold: u8,
    fit: Fit,
    size_base: SizeBase,
    auto_contrast: bool,
    dither: bool,
    chroma_keep: u8,
}

/// 已保存文件的信息（用于在界面上展示）。
struct SavedInfo {
    path: PathBuf,
    width: u32,
    height: u32,
}

pub struct App {
    surface: Option<InputImage>,
    hidden: Option<InputImage>,

    // 参数
    mode: Mode,
    threshold: u8,
    /// 彩色保色强度（0..=100，%）：越低表图越淡、黑底越干净
    chroma_keep: u8,
    fit: Fit,
    size_base: SizeBase,
    max_side: u32,
    auto_contrast: bool,
    dither: bool,
    export_previews: bool,

    // 状态
    preview: Option<Preview>,
    last_snap: ParamSnap,
    dirty: bool,
    error: Option<String>,
    toast: Option<(String, Instant)>,
    last_saved: Option<SavedInfo>,

    // 大图预览浮层
    zoom: Option<ZoomView>,
    hd: Option<HdPreview>,

    // 自检截图（仅当环境变量 PHANTOM_TANK_SHOT 指向一个 PNG 路径时启用）
    shot_path: Option<PathBuf>,
    shot_frames: u32,
    shot_requested: bool,
    shot_done: Arc<AtomicBool>,
}

impl App {
    /// `initial_files`：通过命令行参数（或把图片拖到 exe 图标上）带入的图片，
    /// 第一张作为表图，第二张作为里图。
    pub fn new(cc: &eframe::CreationContext<'_>, initial_files: Vec<PathBuf>) -> Self {
        theme::install(&cc.egui_ctx);
        let mut app = Self {
            surface: None,
            hidden: None,
            mode: Mode::ColorSurface,
            threshold: 128,
            chroma_keep: 100,
            fit: Fit::Cover,
            size_base: SizeBase::Surface,
            max_side: 0,
            auto_contrast: true,
            dither: true,
            export_previews: false,
            preview: None,
            last_snap: ParamSnap {
                mode: Mode::ColorSurface,
                threshold: 128,
                fit: Fit::Cover,
                size_base: SizeBase::Surface,
                auto_contrast: true,
                dither: true,
                chroma_keep: 100,
            },
            dirty: false,
            error: None,
            toast: None,
            last_saved: None,
            zoom: None,
            hd: None,
            shot_path: std::env::var_os("PHANTOM_TANK_SHOT").map(PathBuf::from),
            shot_frames: 0,
            shot_requested: false,
            shot_done: Arc::new(AtomicBool::new(false)),
        };
        for path in initial_files {
            if path.is_file() && is_image_path(&path) {
                if app.surface.is_none() {
                    app.load_slot(&cc.egui_ctx, Slot::Surface, path);
                } else if app.hidden.is_none() {
                    app.load_slot(&cc.egui_ctx, Slot::Hidden, path);
                } else {
                    app.load_slot(&cc.egui_ctx, Slot::Surface, path);
                }
            }
        }
        app
    }

    // ── 状态与数据 ────────────────────────────────────────────────────

    fn param_snap(&self) -> ParamSnap {
        ParamSnap {
            mode: self.mode,
            threshold: self.threshold,
            fit: self.fit,
            size_base: self.size_base,
            auto_contrast: self.auto_contrast,
            dither: self.dither,
            chroma_keep: self.chroma_keep,
        }
    }

    fn options(&self, max_side: u32) -> Options {
        Options {
            mode: self.mode,
            threshold: self.threshold,
            fit: self.fit,
            size_base: self.size_base,
            max_side,
            auto_contrast: self.auto_contrast,
            dither: self.dither,
            chroma_keep: self.chroma_keep as f32 / 100.0,
        }
    }

    fn inputs_ready(&self) -> bool {
        self.surface.is_some() && self.hidden.is_some()
    }

    /// 按当前参数估算的最终输出尺寸。
    fn output_dims(&self) -> Option<(u32, u32)> {
        let base = match self.size_base {
            SizeBase::Surface => self.surface.as_ref()?,
            SizeBase::Hidden => self.hidden.as_ref()?,
        };
        Some(phantom::output_dimensions(
            base.full.width(),
            base.full.height(),
            self.max_side,
        ))
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn load_slot(&mut self, ctx: &Context, slot: Slot, path: PathBuf) {
        match load_rgb(&path) {
            Ok(full) => {
                let (pw, ph) =
                    phantom::output_dimensions(full.width(), full.height(), PREVIEW_MAX_SIDE);
                let small = if (pw, ph) == full.dimensions() {
                    full.clone()
                } else {
                    phantom::fit_image(&full, pw, ph, Fit::Stretch)
                };
                let (tw, th) =
                    phantom::output_dimensions(full.width(), full.height(), THUMB_MAX_SIDE);
                let thumb_img = phantom::fit_image(&full, tw, th, Fit::Stretch);
                let color = egui::ColorImage::from_rgb(
                    [thumb_img.width() as usize, thumb_img.height() as usize],
                    thumb_img.as_raw(),
                );
                let thumb = ctx.load_texture(
                    format!("thumb_{}", slot as u8),
                    color,
                    egui::TextureOptions::LINEAR,
                );
                let size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                let input = InputImage {
                    path,
                    full,
                    small,
                    thumb,
                    size_bytes,
                };
                match slot {
                    Slot::Surface => self.surface = Some(input),
                    Slot::Hidden => self.hidden = Some(input),
                }
                self.error = None;
                self.dirty = true;
                self.last_saved = None;
            }
            Err(err) => {
                self.error = Some(format!("{err:#}"));
            }
        }
    }

    fn clear_slot(&mut self, slot: Slot) {
        match slot {
            Slot::Surface => self.surface = None,
            Slot::Hidden => self.hidden = None,
        }
        self.dirty = true;
        self.last_saved = None;
        self.error = None;
    }

    fn swap_slots(&mut self) {
        std::mem::swap(&mut self.surface, &mut self.hidden);
        self.dirty = true;
        self.last_saved = None;
    }

    fn default_dir(&self) -> Option<PathBuf> {
        let p = self
            .surface
            .as_ref()
            .or(self.hidden.as_ref())
            .map(|i| i.path.as_path())?;
        p.parent().map(Path::to_path_buf)
    }

    fn pick_file(&mut self, ctx: &Context, slot: Slot) {
        let mut dialog = rfd::FileDialog::new()
            .add_filter("图片（PNG / JPG / WebP / BMP / GIF）", IMAGE_EXTS);
        if let Some(dir) = self.default_dir() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.load_slot(ctx, slot, path);
        }
    }

    /// 重新计算预览纹理（输入或参数变化时调用）。
    fn rebuild_preview(&mut self, ctx: &Context) {
        self.dirty = false;
        self.hd = None; // 输入或参数变了，大图预览的高清纹理按需重建
        let (Some(s), Some(h)) = (&self.surface, &self.hidden) else {
            self.preview = None;
            return;
        };
        let opts = self.options(PREVIEW_MAX_SIDE);
        match phantom::generate(&s.small, &h.small, &opts) {
            Ok(generated) => {
                let white = phantom::composite_white(&generated.image);
                let black = phantom::composite_black(&generated.image);
                let checker = phantom::composite_checker(&generated.image, 12);
                let make = |ctx: &Context, name: &str, img: &RgbImage| {
                    let color = egui::ColorImage::from_rgb(
                        [img.width() as usize, img.height() as usize],
                        img.as_raw(),
                    );
                    ctx.load_texture(name, color, egui::TextureOptions::LINEAR)
                };
                self.preview = Some(Preview {
                    white: make(ctx, "preview_white", &white),
                    black: make(ctx, "preview_black", &black),
                    checker: make(ctx, "preview_checker", &checker),
                    width: generated.stats.width,
                    height: generated.stats.height,
                    alpha_mean: generated.stats.alpha_mean,
                });
                self.error = None;
            }
            Err(err) => {
                self.preview = None;
                self.error = Some(format!("生成预览失败：{err:#}"));
            }
        }
    }

    /// 按需生成大图预览用的高清合成纹理（最长边 HD_MAX_SIDE）。
    fn ensure_hd(&mut self, ctx: &Context) {
        if self.hd.is_some() {
            return;
        }
        let (Some(s), Some(h)) = (&self.surface, &self.hidden) else {
            return;
        };
        let opts = self.options(HD_MAX_SIDE);
        let Ok(generated) = phantom::generate(&s.full, &h.full, &opts) else {
            return; // 生成失败时退回 960 预览纹理
        };
        let white = phantom::composite_white(&generated.image);
        let black = phantom::composite_black(&generated.image);
        let checker = phantom::composite_checker(&generated.image, 24);
        let make = |name: &str, img: &RgbImage| {
            let color = egui::ColorImage::from_rgb(
                [img.width() as usize, img.height() as usize],
                img.as_raw(),
            );
            ctx.load_texture(name, color, egui::TextureOptions::LINEAR)
        };
        self.hd = Some(HdPreview {
            white: make("hd_white", &white),
            black: make("hd_black", &black),
            checker: make("hd_checker", &checker),
            width: generated.stats.width,
            height: generated.stats.height,
        });
    }

    /// 打开大图预览浮层。
    fn open_zoom(&mut self, ctx: &Context, req: ZoomOpen) {
        self.ensure_hd(ctx);
        let (kind, split) = match req {
            ZoomOpen::Compare => (None, 0.5),
            ZoomOpen::Kind(k) => (Some(k), 0.5),
        };
        self.zoom = Some(ZoomView {
            kind,
            zoom: 1.0,
            pan: Vec2::ZERO,
            split,
            drag: None,
        });
    }

    /// 以原始分辨率生成并弹出保存对话框。
    fn save_output(&mut self, ctx: &Context) {
        let (Some(s), Some(h)) = (&self.surface, &self.hidden) else {
            return;
        };
        let opts = self.options(self.max_side);
        let generated = match phantom::generate(&s.full, &h.full, &opts) {
            Ok(g) => g,
            Err(err) => {
                self.error = Some(format!("生成失败：{err:#}"));
                return;
            }
        };
        let default_name = default_output_name(&s.path);
        let mut dialog = rfd::FileDialog::new()
            .add_filter("PNG 图片", &["png"])
            .set_file_name(&default_name);
        if let Some(dir) = s.path.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(mut path) = dialog.save_file() else {
            return; // 用户取消
        };
        if path
            .extension()
            .map(|e| !e.eq_ignore_ascii_case("png"))
            .unwrap_or(true)
        {
            path.set_extension("png");
        }
        if let Err(err) = save_rgba_png(&generated.image, &path) {
            self.error = Some(format!("{err:#}"));
            return;
        }
        if self.export_previews {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("phantom")
                .to_string();
            let dir = path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            let _ = save_rgb_png(
                &phantom::composite_white(&generated.image),
                &dir.join(format!("{stem}_白底预览.png")),
            );
            let _ = save_rgb_png(
                &phantom::composite_black(&generated.image),
                &dir.join(format!("{stem}_黑底预览.png")),
            );
        }
        self.error = None;
        self.last_saved = Some(SavedInfo {
            path: path.clone(),
            width: generated.stats.width,
            height: generated.stats.height,
        });
        self.set_toast(format!(
            "已保存：{}（{}×{}）",
            path.display(),
            generated.stats.width,
            generated.stats.height
        ));
        ctx.request_repaint();
    }

    fn handle_dropped_files(&mut self, ctx: &Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        let mut images: Vec<PathBuf> = dropped.into_iter().filter(|p| is_image_path(p)).collect();
        if images.is_empty() {
            return;
        }
        if images.len() >= 2 {
            let second = images.remove(1);
            let first = images.remove(0);
            self.load_slot(ctx, Slot::Surface, first);
            self.load_slot(ctx, Slot::Hidden, second);
        } else {
            let p = images.remove(0);
            if self.surface.is_none() {
                self.load_slot(ctx, Slot::Surface, p);
            } else if self.hidden.is_none() {
                self.load_slot(ctx, Slot::Hidden, p);
            } else {
                // 两张都已有：单张拖入视为替换表图
                self.load_slot(ctx, Slot::Surface, p);
            }
        }
    }

    // ── 界面绘制 ──────────────────────────────────────────────────────

    fn show_header(&self, ui: &mut Ui) {
        egui::Panel::top("header")
            .exact_size(62.0)
            .resizable(false)
            .show_separator_line(true)
            .frame(
                Frame::new()
                    .fill(theme::surface())
                    .inner_margin(Margin::symmetric(18, 10)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(38.0, 38.0), Sense::hover());
                    let painter = ui.painter().clone();
                    painter.rect_filled(rect, 11, theme::ink());
                    painter.circle_filled(
                        rect.right_bottom() + egui::vec2(-9.0, -9.0),
                        5.5,
                        Color32::WHITE,
                    );
                    painter.text(
                        rect.center() + egui::vec2(-1.5, -1.0),
                        Align2::CENTER_CENTER,
                        "幻",
                        theme::bold_font(19.0),
                        Color32::WHITE,
                    );
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add_space(1.0);
                        ui.label(theme::bold("幻影坦克图片生成器", 20.0, theme::fg()));
                        ui.label(theme::text(
                            "同一张透明 PNG：白底看表图，黑底看里图",
                            12.0,
                            theme::text_muted(),
                        ));
                    });
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            ui.label(theme::text("纯 CPU · Rust", 12.0, theme::text_muted()));
                        },
                    );
                });
            });
    }

    fn show_controls(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        egui::Panel::left("controls")
            .exact_size(340.0)
            .resizable(false)
            .show_separator_line(true)
            .frame(
                Frame::new()
                    .fill(theme::surface())
                    .inner_margin(Margin::symmetric(16, 12)),
            )
            .show(ui, |ui| {
                // 底部固定「输出」区：始终可见，不随参数区滚动
                egui::Panel::bottom("controls_output")
                    .resizable(false)
                    .show_separator_line(true)
                    .frame(
                        Frame::new()
                            .fill(theme::surface())
                            .inner_margin(Margin::symmetric(0, 8)),
                    )
                    .show(ui, |ui| {
                        self.show_output_section(ui, &ctx);
                    });

                let mut scroll = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(
                        egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                    );
                // 自检（仅开发用）：PHANTOM_TANK_SCROLL_Y=<像素> 把参数区滚到指定位置再截图
                if let Some(y) = std::env::var("PHANTOM_TANK_SCROLL_Y")
                    .ok()
                    .and_then(|v| v.parse::<f32>().ok())
                {
                    scroll = scroll.vertical_scroll_offset(y);
                }
                scroll
                    .show(ui, |ui| {
                        // ── 1 · 选择图片 ─────────────────────────────
                        section_title(ui, "1", "选择图片");
                        let s_info = self.surface.as_ref().map(slot_info);
                        match Self::slot_card(ui, Slot::Surface, s_info) {
                            SlotAction::Pick => self.pick_file(&ctx, Slot::Surface),
                            SlotAction::Clear => self.clear_slot(Slot::Surface),
                            SlotAction::None => {}
                        }
                        ui.add_space(8.0);
                        let h_info = self.hidden.as_ref().map(slot_info);
                        match Self::slot_card(ui, Slot::Hidden, h_info) {
                            SlotAction::Pick => self.pick_file(&ctx, Slot::Hidden),
                            SlotAction::Clear => self.clear_slot(Slot::Hidden),
                            SlotAction::None => {}
                        }
                        ui.add_space(8.0);
                        {
                            let can_swap = self.inputs_ready();
                            let btn = egui::Button::new(theme::text(
                                "交换表图与里图",
                                12.5,
                                theme::primary_text(),
                            ))
                            .fill(theme::primary_soft())
                            .stroke(Stroke::NONE)
                            .corner_radius(8);
                            if ui
                                .add_enabled_ui(can_swap, |ui| ui.add(btn))
                                .inner
                                .clicked()
                            {
                                self.swap_slots();
                            }
                            ui.add_space(2.0);
                            hint(
                                ui,
                                "也可直接把图拖进窗口：第一张 → 表图，第二张 → 里图。",
                            );
                        }
                        ui.add_space(12.0);

                        // ── 2 · 生成参数 ─────────────────────────────
                        section_title(ui, "2", "生成参数");

                        ui.label(theme::text("分离模式", 12.5, theme::text_sub()));
                        pill_group(
                            ui,
                            &mut self.mode,
                            &[
                                (Mode::Gray, "灰度经典"),
                                (Mode::ColorSurface, "彩色·表图"),
                                (Mode::ColorBalance, "彩色·均衡"),
                                (Mode::ColorHidden, "彩色·里图"),
                            ],
                        );
                        hint(
                            ui,
                            match self.mode {
                                Mode::Gray => "两张图都按灰度精确还原，最经典的幻影坦克效果。",
                                Mode::ColorSurface => {
                                    "白底表图保留原色；黑底里图 = 里图的明暗 + 表图的色相（暗处只剩纯色度影子）。"
                                }
                                Mode::ColorBalance => {
                                    "两张都是彩图时用：里图越亮分走的色度越多（最多一半），两张各保一部分本色。"
                                }
                                Mode::ColorHidden => {
                                    "黑底里图保留原色；白底表图保留明暗结构、色度随里图。"
                                }
                            },
                        );
                        if matches!(self.mode, Mode::ColorSurface | Mode::ColorBalance) {
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.label(theme::text(
                                    "保色强度（表图鲜艳 → 黑底干净）",
                                    12.5,
                                    theme::text_sub(),
                                ));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(theme::bold(
                                            format!("{}%", self.chroma_keep),
                                            13.0,
                                            theme::primary_text(),
                                        ));
                                    },
                                );
                            });
                            ui.spacing_mut().slider_width = (ui.available_width() - 2.0).max(140.0);
                            ui.add(
                                egui::Slider::new(&mut self.chroma_keep, 0..=100)
                                    .show_value(false)
                                    .trailing_fill(true),
                            )
                            .on_hover_text(
                                "白底和黑底的色度是同一份：调低 → 黑底色度影子同步变淡、表图变淡；\
                                 100% = 表图最鲜艳；0% = 两张都无彩（黑底最干净）。",
                            );
                        } else {
                            ui.add_space(8.0);
                        }
                        hint(
                            ui,
                            "单张透明 PNG 的 α 只有一个：白底 W 与黑底 H 的差恒为同一灰度 (W−H = 255(1−α))，\
                             所以两张图的色度必然相同——表图越彩，黑底同处越带它的色相；这是数学上限。",
                        );
                        ui.add_space(8.0);

                        ui.horizontal(|ui| {
                            ui.label(theme::text("分离阈值 T", 12.5, theme::text_sub()));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(theme::bold(
                                        format!("{}", self.threshold),
                                        13.0,
                                        theme::primary_text(),
                                    ));
                                },
                            );
                        });
                        ui.spacing_mut().slider_width = (ui.available_width() - 2.0).max(140.0);
                        ui.add(
                            egui::Slider::new(&mut self.threshold, 0..=255)
                                .show_value(false)
                                .trailing_fill(true),
                        );
                        hint(
                            ui,
                            "T 越小 → 白底表图越清晰；T 越大 → 黑底里图越清晰。默认 128 最均衡。",
                        );
                        ui.add_space(8.0);

                        ui.label(theme::text("尺寸基准", 12.5, theme::text_sub()));
                        pill_group(
                            ui,
                            &mut self.size_base,
                            &[(SizeBase::Surface, "按表图"), (SizeBase::Hidden, "按里图")],
                        );
                        ui.add_space(6.0);
                        ui.label(theme::text("另一张图的适配", 12.5, theme::text_sub()));
                        pill_group(
                            ui,
                            &mut self.fit,
                            &[(Fit::Cover, "覆盖裁剪"), (Fit::Stretch, "拉伸铺满")],
                        );
                        hint(ui, "两图比例不同时：覆盖裁剪居中裁切、不变形；拉伸会横向或纵向变形。");
                        ui.add_space(8.0);

                        ui.horizontal(|ui| {
                            ui.label(theme::text("最大边长", 12.5, theme::text_sub()));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut self.max_side)
                                            .range(0..=16384)
                                            .speed(16)
                                            .suffix(" px"),
                                    )
                                    .on_hover_text(
                                        "0 表示保持基准图原始尺寸；设置后按比例缩小到该边长以内（不会放大）。",
                                    );
                                    ui.label(theme::text("0 = 原始", 11.5, theme::text_muted()));
                                },
                            );
                        });
                        ui.add_space(8.0);

                        ui.checkbox(
                            &mut self.auto_contrast,
                            theme::text("自动对比度（拉伸亮度范围）", 13.0, theme::fg()),
                        )
                        .on_hover_text("生成前按亮度 0.5% / 99.5% 分位自动拉伸两张图，普通照片效果更明显。");
                        ui.checkbox(
                            &mut self.dither,
                            theme::text("有序抖动（减少渐变色带）", 13.0, theme::fg()),
                        )
                        .on_hover_text("8×8 Bayer 抖动，缓解渐变色阶处的色带。");
                        ui.checkbox(
                            &mut self.export_previews,
                            theme::text("保存时同时导出白底/黑底预览图", 13.0, theme::fg()),
                        )
                        .on_hover_text("在保存位置额外生成「_白底预览.png」与「_黑底预览.png」。");
                        ui.add_space(12.0);
                        ui.separator();
                        ui.add_space(6.0);
                        hint(
                            ui,
                            "原理：看图软件把透明 PNG 叠到背景上时按 α·C + 背景·(1−α) 混合。\
                             让同一像素在白底显示表图、黑底显示里图，就能反解出颜色 C 与透明度 α。",
                        );
                        ui.add_space(6.0);
                    });
            });
    }

    /// 「3 · 输出」区：固定在左侧面板底部，不随参数区滚动。
    fn show_output_section(&mut self, ui: &mut Ui, ctx: &Context) {
        section_title(ui, "3", "输出");
                        match self.output_dims() {
                            Some((w, h)) => {
                                ui.label(theme::text(
                                    format!("输出尺寸：{w} × {h} px"),
                                    13.0,
                                    theme::fg(),
                                ));
                            }
                            None => {
                                ui.label(theme::text(
                                    "选择表图和里图后即可保存",
                                    12.5,
                                    theme::text_muted(),
                                ));
                            }
                        }
                        ui.add_space(4.0);
                        let can_save = self.inputs_ready();
                        let save_btn = egui::Button::new(theme::bold(
                            "保存幻影坦克 PNG…",
                            15.0,
                            Color32::WHITE,
                        ))
                        .fill(if can_save {
                            theme::primary()
                        } else {
                            theme::border_strong()
                        })
                        .stroke(Stroke::NONE)
                        .corner_radius(10)
                        .min_size(egui::vec2(ui.available_width(), 42.0));
                        if ui.add_enabled(can_save, save_btn).clicked() {
                            self.save_output(&ctx);
                        }

                        if let Some(saved) = &self.last_saved {
                            ui.add_space(6.0);
                            Frame::new()
                                .fill(theme::success_soft())
                                .corner_radius(10)
                                .inner_margin(Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(theme::text(
                                        format!(
                                            "已保存 {}×{} 的幻影坦克",
                                            saved.width, saved.height
                                        ),
                                        12.5,
                                        theme::success(),
                                    ));
                                    ui.label(theme::text(
                                        elide(&saved.path.display().to_string(), 34),
                                        11.5,
                                        theme::text_sub(),
                                    ));
                                    if ui
                                        .add(
                                            egui::Button::new(theme::text(
                                                "打开所在文件夹",
                                                12.0,
                                                theme::primary_text(),
                                            ))
                                            .fill(Color32::TRANSPARENT)
                                            .stroke(Stroke::new(1.0, theme::border_strong()))
                                            .corner_radius(7),
                                        )
                                        .clicked()
                                    {
                                        if let Some(dir) = saved.path.parent() {
                                            open_folder(dir);
                                        }
                                    }
                                });
                        }

                        if let Some(err) = &self.error {
                            ui.add_space(8.0);
                            Frame::new()
                                .fill(theme::danger_soft())
                                .corner_radius(10)
                                .inner_margin(Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(theme::text(err.clone(), 12.0, theme::danger()));
                                });
                        }
    }

    /// 一张输入图卡片（表图 / 里图）。
    fn slot_card(ui: &mut Ui, slot: Slot, info: Option<SlotInfo>) -> SlotAction {
        let (title, sub, dot_color, ph_bg) = match slot {
            Slot::Surface => (
                "表图",
                "白底 / 浅色背景上看到",
                Color32::WHITE,
                Color32::WHITE,
            ),
            Slot::Hidden => ("里图", "黑底 / 深色背景上看到", theme::ink(), theme::ink()),
        };
        let mut action = SlotAction::None;

        Frame::new()
            .fill(theme::surface_alt())
            .stroke(Stroke::new(1.0, theme::border()))
            .corner_radius(12)
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    // 缩略图区域（62×62，固定尺寸保证两张卡片对齐）
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(62.0, 62.0), Sense::hover());
                    let painter = ui.painter().clone();
                    painter.rect_filled(rect, 9, ph_bg);
                    let border = match slot {
                        Slot::Surface => theme::border(),
                        Slot::Hidden => Color32::from_rgb(58, 70, 90),
                    };
                    painter.rect_stroke(rect, 9, Stroke::new(1.0, border), StrokeKind::Inside);
                    match &info {
                        Some(i) => {
                            let avail = rect.size() - egui::vec2(10.0, 10.0);
                            let s = (avail.x / i.thumb_size.x.max(1.0))
                                .min(avail.y / i.thumb_size.y.max(1.0))
                                .min(1.0);
                            let size = egui::vec2(
                                (i.thumb_size.x * s).max(1.0),
                                (i.thumb_size.y * s).max(1.0),
                            );
                            painter.image(
                                i.thumb_id,
                                Rect::from_center_size(rect.center(), size),
                                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        }
                        None => {
                            let fg = match slot {
                                Slot::Surface => theme::text_muted(),
                                Slot::Hidden => Color32::from_rgb(110, 124, 146),
                            };
                            painter.text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                "＋",
                                theme::font(24.0),
                                fg,
                            );
                        }
                    }
                    ui.add_space(2.0);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            let (dot, _) =
                                ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
                            let p = ui.painter().clone();
                            p.circle_filled(dot.center(), 4.5, dot_color);
                            p.circle_stroke(
                                dot.center(),
                                4.5,
                                Stroke::new(1.0, theme::border_strong()),
                            );
                            ui.label(theme::bold(title, 14.0, theme::fg()));
                        });
                        ui.label(theme::text(sub, 11.5, theme::text_muted()));
                        match &info {
                            Some(i) => {
                                let resp = ui.add(
                                    egui::Label::new(theme::bold(i.name.clone(), 12.5, theme::text_sub()))
                                        .truncate(),
                                );
                                resp.on_hover_text(i.path_text.clone());
                                ui.label(theme::text(i.meta.clone(), 11.0, theme::text_muted()));
                            }
                            None => {
                                ui.label(theme::text("尚未选择图片", 12.0, theme::text_muted()));
                            }
                        }
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let pick = egui::Button::new(theme::text(
                        if info.is_some() { "更换图片…" } else { "选择图片…" },
                        12.5,
                        theme::primary_text(),
                    ))
                    .fill(theme::primary_soft())
                    .stroke(Stroke::NONE)
                    .corner_radius(8);
                    if ui.add(pick).clicked() {
                        action = SlotAction::Pick;
                    }
                    if info.is_some() {
                        let clear = egui::Button::new(theme::text("清除", 12.5, theme::text_sub()))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0, theme::border()))
                            .corner_radius(8);
                        if ui.add(clear).clicked() {
                            action = SlotAction::Clear;
                        }
                    }
                });
            });
        action
    }

    fn show_previews(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let req = egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(theme::bg())
                    .inner_margin(Margin::same(18)),
            )
            .show(ui, |ui| match &self.preview {
                Some(preview) => self.show_preview_cards(ui, preview),
                None => {
                    Self::show_empty_state(ui);
                    None
                }
            })
            .inner;
        if let Some(req) = req {
            self.open_zoom(&ctx, req);
        }
    }

    /// 三张预览卡 + 顶部「放大预览 · 对比」按钮；返回 Some 表示用户请求打开大图预览。
    fn show_preview_cards(&self, ui: &mut Ui, preview: &Preview) -> Option<ZoomOpen> {
        let mut req = None;
        ui.horizontal(|ui| {
            ui.label(theme::bold("效果预览", 15.0, theme::fg()));
            ui.label(theme::text(
                format!(
                    "预览 {}×{} · α 平均 {:.0}",
                    preview.width, preview.height, preview.alpha_mean
                ),
                12.0,
                theme::text_muted(),
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let btn = egui::Button::new(theme::bold(
                    "放大预览 · 对比",
                    12.5,
                    theme::primary_text(),
                ))
                .fill(theme::primary_soft())
                .stroke(Stroke::NONE)
                .corner_radius(8);
                if ui
                    .add(btn)
                    .on_hover_text(
                        "点开大图：滚轮缩放、按住拖动平移，左右拖动中间圆钮对比白底与黑底。",
                    )
                    .clicked()
                {
                    req = Some(ZoomOpen::Compare);
                }
                ui.add_space(8.0);
                ui.label(theme::text(
                    "点击任意预览卡也可放大",
                    12.0,
                    theme::text_muted(),
                ));
            });
        });
        ui.add_space(4.0);

        let gap = 12.0;
        let card_w = ((ui.available_width() - gap * 2.0) / 3.0).floor().max(160.0);
        let img_area_h = (ui.available_height() - 92.0).max(160.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (kind, title, caption) in [
                (
                    PreviewKind::White,
                    "白底预览 · 表图",
                    "放到白底 / 浅色界面上看到的样子",
                ),
                (
                    PreviewKind::Black,
                    "黑底预览 · 里图",
                    "放到黑底 / 深色模式上看到的样子",
                ),
                (
                    PreviewKind::Checker,
                    "透明图层",
                    "棋盘格处透明，即 PNG 原样",
                ),
            ] {
                if self.preview_card(ui, preview, kind, title, caption, card_w, img_area_h) {
                    req = Some(match kind {
                        PreviewKind::Checker => ZoomOpen::Kind(PreviewKind::Checker),
                        _ => ZoomOpen::Compare,
                    });
                }
            }
        });
        req
    }

    #[allow(clippy::too_many_arguments)]
    fn preview_card(
        &self,
        ui: &mut Ui,
        preview: &Preview,
        kind: PreviewKind,
        title: &str,
        caption: &str,
        card_w: f32,
        img_area_h: f32,
    ) -> bool {
        let tex = match kind {
            PreviewKind::White => &preview.white,
            PreviewKind::Black => &preview.black,
            PreviewKind::Checker => &preview.checker,
        };
        let inner_w = (card_w - 24.0).max(60.0);
        let area_bg = match kind {
            PreviewKind::White => Color32::from_rgb(232, 237, 245),
            PreviewKind::Black => theme::ink(),
            PreviewKind::Checker => theme::surface_alt(),
        };

        let card_resp = Frame::new()
            .fill(theme::surface())
            .stroke(Stroke::new(1.0, theme::border()))
            .corner_radius(14)
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                // 父布局是横向的（三张卡片并排），这里必须先切回纵向，否则卡片内部会横着排。
                ui.vertical(|ui| {
                ui.set_width(inner_w);
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), Sense::hover());
                    let p = ui.painter().clone();
                    match kind {
                        PreviewKind::White => {
                            p.rect_filled(dot, 4, Color32::WHITE);
                            p.rect_stroke(dot, 4, Stroke::new(1.0, theme::border_strong()), StrokeKind::Inside);
                        }
                        PreviewKind::Black => {
                            p.rect_filled(dot, 4, theme::ink());
                        }
                        PreviewKind::Checker => {
                            p.rect_filled(dot, 4, Color32::from_rgb(246, 246, 246));
                            let half = dot.width() * 0.5;
                            p.rect_filled(
                                Rect::from_min_size(dot.min, egui::vec2(half, half)),
                                0,
                                Color32::from_rgb(190, 190, 190),
                            );
                            p.rect_filled(
                                Rect::from_min_size(
                                    dot.min + egui::vec2(half, half),
                                    egui::vec2(half, half),
                                ),
                                0,
                                Color32::from_rgb(190, 190, 190),
                            );
                            p.rect_stroke(dot, 4, Stroke::new(1.0, theme::border_strong()), StrokeKind::Inside);
                        }
                    }
                    ui.label(theme::bold(title, 14.0, theme::fg()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(theme::text("点击放大", 11.0, theme::text_muted()));
                    });
                });
                ui.add_space(6.0);

                // 图片放进带底色的展示区，按比例完整显示、居中
                Frame::new()
                    .fill(area_bg)
                    .corner_radius(10)
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| {
                        let avail_w = (inner_w - 12.0).max(40.0);
                        let avail_h = (img_area_h - 12.0).max(60.0);
                        let tw = preview.width as f32;
                        let th = preview.height as f32;
                        let scale = (avail_w / tw).min(avail_h / th).min(1.0);
                        let size = egui::vec2((tw * scale).max(1.0), (th * scale).max(1.0));
                        ui.allocate_ui_with_layout(
                            egui::vec2(avail_w, avail_h),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.set_min_height(avail_h);
                                let pad = ((avail_h - size.y) * 0.5).max(0.0);
                                ui.add_space(pad);
                                ui.add(
                                    egui::Image::from_texture(SizedTexture::new(
                                        tex.id(),
                                        size,
                                    ))
                                    .corner_radius(6),
                                );
                                ui.add_space(pad);
                            },
                        );
                    });
                ui.add_space(6.0);
                ui.label(theme::text(caption, 11.5, theme::text_muted()));
                });
            })
            .response
            .interact(Sense::click());
        let clicked = card_resp.clicked();
        let card_resp = card_resp
            .on_hover_cursor(egui::CursorIcon::ZoomIn)
            .on_hover_text("点击查看大图：滚轮缩放、按住拖动平移，左右拖动中间圆钮对比白底与黑底");
        // 悬停时描一圈主色边框，提示卡片可点。
        if card_resp.hovered() {
            ui.painter().rect_stroke(
                card_resp.rect,
                14,
                Stroke::new(1.5, theme::primary()),
                StrokeKind::Inside,
            );
        }
        clicked
    }

    fn show_empty_state(ui: &mut Ui) {
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let painter = ui.painter().clone();
        let card = rect.shrink2(egui::vec2(8.0, 10.0));
        painter.rect_filled(card, 18, theme::surface());
        painter.rect_stroke(
            card,
            18,
            Stroke::new(1.0, theme::border()),
            StrokeKind::Inside,
        );

        let c = card.center();
        // 并排的「表图 / 里图」示意卡片
        let white_rect = Rect::from_center_size(c + egui::vec2(-74.0, -40.0), egui::vec2(128.0, 86.0));
        let black_rect = Rect::from_center_size(c + egui::vec2(74.0, -40.0), egui::vec2(128.0, 86.0));
        painter.rect_filled(white_rect, 14, Color32::WHITE);
        painter.rect_stroke(
            white_rect,
            14,
            Stroke::new(1.0, theme::border_strong()),
            StrokeKind::Inside,
        );
        painter.text(
            white_rect.center(),
            Align2::CENTER_CENTER,
            "表图",
            theme::bold_font(17.0),
            theme::text_muted(),
        );
        painter.rect_filled(black_rect, 14, theme::ink());
        painter.text(
            black_rect.center(),
            Align2::CENTER_CENTER,
            "里图",
            theme::bold_font(17.0),
            Color32::from_rgb(150, 162, 180),
        );

        painter.text(
            c + egui::vec2(0.0, 46.0),
            Align2::CENTER_CENTER,
            "把表图和里图拖到这里，或在左侧选择图片",
            theme::bold_font(17.0),
            theme::fg(),
        );
        painter.text(
            c + egui::vec2(0.0, 74.0),
            Align2::CENTER_CENTER,
            "表图 → 白底 / 浅色背景上看到的画面　·　里图 → 黑底 / 深色背景上看到的画面",
            theme::font(13.0),
            theme::text_sub(),
        );
        painter.text(
            c + egui::vec2(0.0, 100.0),
            Align2::CENTER_CENTER,
            "拖入两张图片：第一张自动作为表图，第二张作为里图",
            theme::font(12.0),
            theme::text_muted(),
        );
    }

    /// 大图预览浮层：滚轮缩放、拖动平移，左右拖动分隔圆钮对比白底 / 黑底。
    fn show_zoom_overlay(&mut self, ctx: &Context) {
        let Some(mut view) = self.zoom.take() else {
            return;
        };
        let Some(preview) = self.preview.as_ref() else {
            return;
        };
        // 纹理优先用高清版本；还没生成好就退回 960 预览纹理。
        let (tex_w, tex_h, tex_white, tex_black, tex_checker) = match &self.hd {
            Some(hd) => (
                hd.width,
                hd.height,
                hd.white.id(),
                hd.black.id(),
                hd.checker.id(),
            ),
            None => (
                preview.width,
                preview.height,
                preview.white.id(),
                preview.black.id(),
                preview.checker.id(),
            ),
        };

        let screen = ctx.content_rect();
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));

        egui::Area::new(egui::Id::unique("zoom_overlay"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.set_clip_rect(screen);
                let (screen_rect, _) = ui.allocate_exact_size(screen.size(), Sense::hover());
                let panel = screen_rect.shrink2(egui::vec2(24.0, 20.0));

                // 点面板外的遮罩关闭
                let click_pos = ui.input(|i| {
                    i.pointer
                        .primary_clicked()
                        .then(|| i.pointer.interact_pos())
                        .flatten()
                });
                if let Some(p) = click_pos {
                    if screen_rect.contains(p) && !panel.contains(p) {
                        close = true;
                    }
                }

                let painter = ui.painter_at(screen_rect);
                painter.rect_filled(screen_rect, 0, Color32::from_black_alpha(156));
                painter.rect_filled(
                    panel.translate(egui::vec2(0.0, 8.0)),
                    18,
                    Color32::from_black_alpha(50),
                );
                painter.rect_filled(panel, 18, theme::surface());
                painter.rect_stroke(panel, 18, Stroke::new(1.0, theme::border()), StrokeKind::Inside);

                let pad = 16.0;
                let toolbar = Rect::from_min_max(
                    egui::pos2(panel.left() + pad, panel.top() + 9.0),
                    egui::pos2(panel.right() - pad, panel.top() + 55.0),
                );
                let canvas = Rect::from_min_max(
                    egui::pos2(panel.left() + pad, toolbar.bottom() + 7.0),
                    egui::pos2(panel.right() - pad, panel.bottom() - pad),
                );
                let fit = fit_scale(tex_w, tex_h, canvas);

                // ── 工具栏：视图切换 + 缩放控制 ──
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(toolbar)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(theme::bold("大图预览", 16.0, theme::fg()));
                        ui.add_space(4.0);
                        for (val, label) in [
                            (None, "对比"),
                            (Some(PreviewKind::White), "白底"),
                            (Some(PreviewKind::Black), "黑底"),
                            (Some(PreviewKind::Checker), "透明图层"),
                        ] {
                            let selected = view.kind == val;
                            let (fill, fg, stroke) = if selected {
                                (
                                    theme::primary_soft(),
                                    theme::primary_text(),
                                    Stroke::new(1.2, theme::primary()),
                                )
                            } else {
                                (
                                    theme::surface(),
                                    theme::text_sub(),
                                    Stroke::new(1.0, theme::border()),
                                )
                            };
                            let text = if selected {
                                theme::bold(label, 13.0, fg)
                            } else {
                                theme::text(label, 13.0, fg)
                            };
                            let btn = egui::Button::new(text)
                                .fill(fill)
                                .stroke(stroke)
                                .corner_radius(9)
                                .min_size(egui::vec2(56.0, 30.0));
                            if ui.add(btn).clicked() && !selected {
                                view.kind = val;
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if ui
                                .add(tool_btn("×", 32.0, Some(18.0)))
                                .on_hover_text("关闭（Esc）")
                                .clicked()
                            {
                                close = true;
                            }
                            if ui
                                .add(tool_btn("1:1", 46.0, None))
                                .on_hover_text("按 100% 原始像素显示")
                                .clicked()
                            {
                                view.zoom = (1.0 / fit).clamp(ZOOM_MIN, ZOOM_MAX);
                                view.pan = Vec2::ZERO;
                            }
                            if ui
                                .add(tool_btn("适应窗口", 72.0, None))
                                .on_hover_text("整张图完整显示（双击画布同效）")
                                .clicked()
                            {
                                view.zoom = 1.0;
                                view.pan = Vec2::ZERO;
                            }
                            if ui
                                .add(tool_btn("+", 32.0, None))
                                .on_hover_text("放大（滚轮上滚）")
                                .clicked()
                            {
                                zoom_at(&mut view, fit, canvas, canvas.center(), 1.25);
                            }
                            ui.label(theme::bold(
                                format!("{:.0}%", fit * view.zoom * 100.0),
                                13.0,
                                theme::fg(),
                            ));
                            if ui
                                .add(tool_btn("−", 32.0, None))
                                .on_hover_text("缩小（滚轮下滚）")
                                .clicked()
                            {
                                zoom_at(&mut view, fit, canvas, canvas.center(), 0.8);
                            }
                            ui.label(theme::text("缩放", 12.5, theme::text_sub()));
                        });
                    },
                );

                // ── 画布：底色 + 交互 + 绘制 ──
                let backdrop = match view.kind {
                    None => Color32::from_rgb(24, 28, 36),
                    Some(PreviewKind::White) => Color32::from_rgb(232, 237, 245),
                    Some(PreviewKind::Black) => theme::ink(),
                    Some(PreviewKind::Checker) => theme::surface_alt(),
                };
                let cp = ui.painter_at(canvas);
                cp.rect_filled(canvas, 12, backdrop);

                let resp = ui.interact(canvas, ui.scope_id().with("zoom_canvas"), Sense::click_and_drag());
                let pointer = ui.input(|i| i.pointer.hover_pos());
                let split_x = canvas.left() + canvas.width() * view.split;
                let near_handle = pointer.is_some_and(|p| {
                    view.kind.is_none() && canvas.contains(p) && (p.x - split_x).abs() <= 18.0
                });

                if resp.drag_started() {
                    view.drag = Some(if near_handle {
                        ZoomDrag::Split
                    } else {
                        ZoomDrag::Pan
                    });
                }
                if resp.dragged() {
                    match view.drag {
                        Some(ZoomDrag::Split) => {
                            if let Some(p) = pointer {
                                view.split =
                                    ((p.x - canvas.left()) / canvas.width()).clamp(0.02, 0.98);
                            }
                        }
                        _ => view.pan += resp.drag_delta(),
                    }
                }
                if resp.drag_stopped() {
                    view.drag = None;
                }
                if resp.double_clicked() {
                    view.zoom = 1.0;
                    view.pan = Vec2::ZERO;
                }
                // 滚轮以指针为锚点缩放
                if view.drag.is_none() {
                    if let Some(p) = pointer.filter(|p| canvas.contains(*p)) {
                        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                        if scroll.abs() > 0.01 {
                            zoom_at(&mut view, fit, canvas, p, (scroll * 0.0022).exp());
                        }
                        let icon = if near_handle {
                            egui::CursorIcon::ResizeHorizontal
                        } else if view.zoom > 1.02 {
                            egui::CursorIcon::Grab
                        } else {
                            egui::CursorIcon::Default
                        };
                        ui.ctx().set_cursor_icon(icon);
                    }
                } else if view.drag == Some(ZoomDrag::Split) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                } else {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }

                // 根据最新视图算图像矩形（限制平移，最多把图像边推到画布边）
                let scale = fit * view.zoom;
                let img_size = egui::vec2(tex_w as f32 * scale, tex_h as f32 * scale);
                let lim = ((img_size - canvas.size()) * 0.5).max(Vec2::ZERO);
                view.pan.x = view.pan.x.clamp(-lim.x, lim.x);
                view.pan.y = view.pan.y.clamp(-lim.y, lim.y);
                let img_rect = Rect::from_center_size(canvas.center() + view.pan, img_size);
                let split_x = canvas.left() + canvas.width() * view.split;
                let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));

                match view.kind {
                    None => {
                        // 左半白底、右半黑底，按分隔线裁剪两份合成
                        let vis = img_rect.intersect(canvas);
                        if vis.width() > 0.0 && vis.height() > 0.0 {
                            if split_x > vis.left() {
                                let clip = Rect::from_min_max(
                                    vis.min,
                                    egui::pos2(split_x.min(vis.max.x), vis.max.y),
                                );
                                cp.with_clip_rect(clip).image(
                                    tex_white,
                                    img_rect,
                                    uv,
                                    Color32::WHITE,
                                );
                            }
                            if split_x < vis.right() {
                                let clip = Rect::from_min_max(
                                    egui::pos2(split_x.max(vis.min.x), vis.min.y),
                                    vis.max,
                                );
                                cp.with_clip_rect(clip).image(
                                    tex_black,
                                    img_rect,
                                    uv,
                                    Color32::WHITE,
                                );
                            }
                        }
                        // 分隔线 + 可拖动的圆钮
                        cp.rect_filled(
                            Rect::from_min_max(
                                egui::pos2(split_x - 1.0, canvas.top()),
                                egui::pos2(split_x + 1.0, canvas.bottom()),
                            ),
                            0,
                            Color32::from_white_alpha(235),
                        );
                        let hc = egui::pos2(split_x, canvas.center().y);
                        cp.circle_filled(hc + egui::vec2(0.0, 1.5), 19.0, Color32::from_black_alpha(80));
                        cp.circle_filled(hc, 19.0, Color32::WHITE);
                        cp.circle_stroke(hc, 19.0, Stroke::new(1.0, theme::border_strong()));
                        for dir in [-1.0f32, 1.0f32] {
                            let tip = hc + egui::vec2(dir * 10.0, 0.0);
                            let base_x = hc.x + dir * 3.0;
                            cp.add(egui::Shape::convex_polygon(
                                vec![
                                    tip,
                                    egui::pos2(base_x, hc.y - 5.5),
                                    egui::pos2(base_x, hc.y + 5.5),
                                ],
                                theme::ink(),
                                Stroke::NONE,
                            ));
                        }
                    }
                    Some(kind) => {
                        let tex = match kind {
                            PreviewKind::White => tex_white,
                            PreviewKind::Black => tex_black,
                            PreviewKind::Checker => tex_checker,
                        };
                        cp.image(tex, img_rect, uv, Color32::WHITE);
                    }
                }

                // 角标与操作提示
                let chip_bg = Color32::from_rgba_unmultiplied(20, 28, 40, 214);
                let tl = canvas.left_top() + egui::vec2(14.0, 14.0);
                let tr = canvas.right_top() + egui::vec2(-14.0, 14.0);
                match view.kind {
                    None => {
                        paint_chip(&cp, "白底 · 表图", tl, Align2::LEFT_TOP, chip_bg);
                        paint_chip(&cp, "黑底 · 里图", tr, Align2::RIGHT_TOP, chip_bg);
                    }
                    Some(PreviewKind::White) => {
                        paint_chip(&cp, "白底预览 · 表图", tl, Align2::LEFT_TOP, chip_bg);
                    }
                    Some(PreviewKind::Black) => {
                        paint_chip(&cp, "黑底预览 · 里图", tl, Align2::LEFT_TOP, chip_bg);
                    }
                    Some(PreviewKind::Checker) => {
                        paint_chip(&cp, "透明图层（棋盘格）", tl, Align2::LEFT_TOP, chip_bg);
                    }
                }
                let tips = match view.kind {
                    None => "左右拖动中间圆钮对比白底 / 黑底 · 滚轮缩放 · 按住拖动平移 · 双击适应窗口 · Esc 关闭",
                    Some(_) => "滚轮缩放 · 按住拖动平移 · 双击适应窗口 · Esc 关闭",
                };
                paint_chip(
                    &cp,
                    tips,
                    canvas.left_bottom() + egui::vec2(14.0, -14.0),
                    Align2::LEFT_BOTTOM,
                    chip_bg,
                );
            });

        if close {
            self.zoom = None;
        } else {
            self.zoom = Some(view);
        }
    }

    fn show_drop_overlay(&self, ctx: &Context) {
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if !hovering {
            return;
        }
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::unique("drop_overlay"))
            .order(egui::Order::Tooltip)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.set_clip_rect(screen);
                let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::hover());
                let painter = ui.painter().clone();
                painter.rect_filled(rect, 0, Color32::from_rgba_unmultiplied(238, 244, 255, 236));
                let inset = rect.shrink(28.0);
                painter.rect_stroke(
                    inset,
                    20,
                    Stroke::new(2.0, theme::primary()),
                    StrokeKind::Inside,
                );
                painter.text(
                    inset.center() - egui::vec2(0.0, 16.0),
                    Align2::CENTER_CENTER,
                    "松开鼠标放入图片",
                    theme::bold_font(22.0),
                    theme::primary_text(),
                );
                painter.text(
                    inset.center() + egui::vec2(0.0, 20.0),
                    Align2::CENTER_CENTER,
                    "第一张 → 表图（白底可见），第二张 → 里图（黑底可见）",
                    theme::font(14.0),
                    theme::text_sub(),
                );
            });
    }

    fn show_toast(&mut self, ctx: &Context) {
        let expired = self
            .toast
            .as_ref()
            .map(|(_, at)| at.elapsed() > Duration::from_secs(3))
            .unwrap_or(false);
        if expired {
            self.toast = None;
            return;
        }
        let Some((msg, _)) = &self.toast else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(200));
        egui::Area::new(egui::Id::unique("toast"))
            .order(egui::Order::Tooltip)
            .anchor(Align2::CENTER_BOTTOM, [0.0, -24.0])
            .show(ctx, |ui| {
                Frame::new()
                    .fill(theme::ink())
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(16, 9))
                    .show(ui, |ui| {
                        ui.label(theme::text(msg.clone(), 13.0, Color32::WHITE));
                    });
            });
    }
}

impl App {
    /// 自检用：设置环境变量 `PHANTOM_TANK_SHOT=<png路径>` 时，渲染若干帧后
    /// 请求一次窗口截图写入该路径，然后自动退出。仅用于开发验证。
    fn handle_screenshot(&mut self, ctx: &Context) {
        let Some(path) = self.shot_path.clone() else {
            return;
        };
        self.shot_frames += 1;
        ctx.request_repaint();
        if !self.shot_requested && self.shot_frames >= 8 {
            self.shot_requested = true;
            let done = self.shot_done.clone();
            ctx.request_screenshot(move |image| {
                let w = image.width() as u32;
                let h = image.height() as u32;
                let raw = image.as_raw().to_vec();
                if let Some(rgba) = image::RgbaImage::from_raw(w, h, raw) {
                    let _ = rgba.save(&path);
                }
                done.store(true, Ordering::Relaxed);
            });
        }
        if self.shot_requested {
            let finished = self.shot_done.load(Ordering::Relaxed);
            if (finished && self.shot_frames >= 12) || self.shot_frames >= 900 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        self.handle_dropped_files(&ctx);
        let snap = self.param_snap();
        if snap != self.last_snap {
            self.last_snap = snap;
            self.dirty = true;
        }
        if self.dirty {
            self.rebuild_preview(&ctx);
        }

        // 自检（仅开发用）：PHANTOM_TANK_ZOOM=compare|white|black|checker[:缩放倍数[:分隔线位置]]
        if self.zoom.is_none() && self.preview.is_some() {
            if let Ok(v) = std::env::var("PHANTOM_TANK_ZOOM") {
                let mut parts = v.trim().split(':');
                let req = match parts.next().unwrap_or("") {
                    "compare" => Some(ZoomOpen::Compare),
                    "white" => Some(ZoomOpen::Kind(PreviewKind::White)),
                    "black" => Some(ZoomOpen::Kind(PreviewKind::Black)),
                    "checker" => Some(ZoomOpen::Kind(PreviewKind::Checker)),
                    _ => None,
                };
                if let Some(req) = req {
                    self.open_zoom(&ctx, req);
                    if let Some(view) = self.zoom.as_mut() {
                        if let Some(z) = parts.next().and_then(|s| s.parse::<f32>().ok()) {
                            view.zoom = z.clamp(ZOOM_MIN, ZOOM_MAX);
                        }
                        if let Some(sp) = parts.next().and_then(|s| s.parse::<f32>().ok()) {
                            view.split = sp.clamp(0.02, 0.98);
                        }
                    }
                    ctx.request_repaint();
                }
            }
        }

        self.show_header(ui);
        self.show_controls(ui);
        self.show_previews(ui);
        self.show_zoom_overlay(&ctx);
        self.show_drop_overlay(&ctx);
        self.show_toast(&ctx);
        self.handle_screenshot(&ctx);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::bg().to_normalized_gamma_f32()
    }
}

// ── 小工具 ────────────────────────────────────────────────────────────

fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let e = e.to_ascii_lowercase();
            IMAGE_EXTS.contains(&e.as_str())
        })
        .unwrap_or(false)
}

fn default_output_name(surface: &Path) -> String {
    let stem = surface
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("幻影坦克");
    format!("{stem}_幻影坦克.png")
}

/// 按字符数截断，超出时以省略号结尾。
fn elide(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn format_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn slot_info(input: &InputImage) -> SlotInfo {
    let ts = input.thumb.resolution_vec2();
    let name = input
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("未命名")
        .to_string();
    SlotInfo {
        thumb_id: input.thumb.id(),
        thumb_size: egui::vec2(ts.x.max(1.0), ts.y.max(1.0)),
        name: elide(&name, 18),
        meta: format!(
            "{}×{} · {}",
            input.full.width(),
            input.full.height(),
            format_size(input.size_bytes)
        ),
        path_text: input.path.display().to_string(),
    }
}

fn section_title(ui: &mut Ui, index: &str, title: &str) {
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::hover());
        let p = ui.painter().clone();
        p.circle_filled(rect.center(), 9.0, theme::primary_soft());
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            index,
            theme::bold_font(11.0),
            theme::primary_text(),
        );
        ui.add_space(1.0);
        ui.label(theme::bold(title, 13.5, theme::fg()));
    });
    ui.add_space(5.0);
}

fn hint(ui: &mut Ui, text: impl Into<String>) {
    ui.label(theme::text(text, 11.5, theme::text_muted()));
}

/// 等宽分段选择按钮。
fn pill_group<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, options: &[(T, &str)]) {
    let total_w = ui.available_width();
    let n = options.len().max(1) as f32;
    let gap = 6.0;
    let w = ((total_w - gap * (n - 1.0)) / n).floor().max(40.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (val, label) in options {
            let selected = *current == *val;
            let (fill, fg, stroke) = if selected {
                (
                    theme::primary_soft(),
                    theme::primary_text(),
                    Stroke::new(1.2, theme::primary()),
                )
            } else {
                (
                    theme::surface(),
                    theme::text_sub(),
                    Stroke::new(1.0, theme::border()),
                )
            };
            let text = if selected {
                theme::bold(*label, 12.5, fg)
            } else {
                theme::text(*label, 12.5, fg)
            };
            let btn = egui::Button::new(text)
                .fill(fill)
                .stroke(stroke)
                .corner_radius(9);
            if ui.add_sized([w, 31.0], btn).clicked() && !selected {
                *current = *val;
            }
        }
    });
}

fn open_folder(dir: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(dir).spawn();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = dir;
    }
}

/// 大图预览「适应窗口」时的屏幕缩放（屏幕像素 / 图像像素）。
fn fit_scale(w: u32, h: u32, canvas: Rect) -> f32 {
    let avail = (canvas.size() - egui::vec2(28.0, 28.0)).max(egui::vec2(1.0, 1.0));
    ((avail.x / w.max(1) as f32).min(avail.y / h.max(1) as f32)).max(0.01)
}

/// 以屏幕点 anchor 为锚点缩放 factor 倍：锚点下的图像位置保持不动。
fn zoom_at(view: &mut ZoomView, fit: f32, canvas: Rect, anchor: egui::Pos2, factor: f32) {
    let old_scale = fit * view.zoom;
    let center = canvas.center() + view.pan;
    let rel = (anchor - center) / old_scale.max(1e-6);
    let new_zoom = (view.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
    let new_scale = fit * new_zoom;
    view.zoom = new_zoom;
    view.pan = anchor - canvas.center() - rel * new_scale;
}

/// 大图预览工具栏按钮。
fn tool_btn(label: &str, min_w: f32, font_size: Option<f32>) -> egui::Button<'static> {
    let size = font_size.unwrap_or(13.0);
    egui::Button::new(theme::text(label.to_string(), size, theme::fg()))
        .fill(theme::surface())
        .stroke(Stroke::new(1.0, theme::border_strong()))
        .corner_radius(8)
        .min_size(egui::vec2(min_w, 30.0))
}

/// 在大图预览画布上画一个半透明文字标签。
fn paint_chip(
    painter: &egui::Painter,
    text: &str,
    pos: egui::Pos2,
    align: Align2,
    bg: Color32,
) {
    let galley = painter.layout_no_wrap(text.to_string(), theme::bold_font(13.0), Color32::WHITE);
    let pad = egui::vec2(10.0, 5.0);
    let rect = align.anchor_size(pos, galley.size() + pad * 2.0);
    painter.rect_filled(rect, 8, bg);
    painter.galley(rect.min + pad, galley, Color32::WHITE);
}