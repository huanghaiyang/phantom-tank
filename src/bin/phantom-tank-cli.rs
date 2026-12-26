//! 幻影坦克命令行工具：批量生成 / 导出预览图。

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use phantom_tank::io::{load_rgb, save_rgb_png, save_rgba_png};
use phantom_tank::phantom::{self, Fit, Mode, Options, SizeBase};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    name = "phantom-tank-cli",
    version,
    about = "幻影坦克图片生成器（命令行）：白底看表图，黑底看里图"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 由表图 + 里图生成幻影坦克 PNG
    Generate(GenerateArgs),
    /// 把幻影坦克 PNG 叠到白底 / 黑底 / 棋盘格上导出预览图
    Preview(PreviewArgs),
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeArg {
    /// 灰度（经典）：两张图都能精确还原（无彩色）
    Gray,
    /// 彩色（表图真彩，默认）：白底表图保留原色（整体提亮、色相不变）；黑底里图 = 里图明暗 + 表图色相
    #[value(alias = "surface", alias = "color")]
    ColorSurface,
    /// 彩色（均衡）：两张都是彩图时用——里图越亮越分走一部分色度，两张各保一部分自己的颜色
    #[value(alias = "balance")]
    ColorBalance,
    /// 彩色（里图真彩）：黑底精确还原里图颜色；白底表图保留明暗结构，色度随里图
    #[value(alias = "hidden")]
    ColorHidden,
}

#[derive(Clone, Copy, ValueEnum)]
enum FitArg {
    /// 等比放大并居中裁剪，铺满画布
    Cover,
    /// 直接拉伸
    Stretch,
}

#[derive(Clone, Copy, ValueEnum)]
enum BaseArg {
    /// 以表图尺寸为准
    Surface,
    /// 以里图尺寸为准
    Hidden,
}

#[derive(Args)]
struct GenerateArgs {
    /// 表图（白底 / 浅色背景上看到的图）
    #[arg(long)]
    surface: PathBuf,
    /// 里图（黑底 / 深色背景上看到的图）
    #[arg(long)]
    hidden: PathBuf,
    /// 输出的幻影坦克 PNG 路径
    #[arg(long, short = 'o')]
    out: PathBuf,
    /// 分离模式（默认 color-surface：白底表图保色）
    #[arg(long, value_enum, default_value = "color-surface")]
    mode: ModeArg,
    /// 分离阈值 0-255：越小表图越清晰，越大里图越清晰
    #[arg(long, default_value_t = 128)]
    threshold: u8,
    /// 彩色保色强度 0-100：越低表图越淡、黑底越干净（0 = 两张都无彩）
    #[arg(long, default_value_t = 100)]
    chroma: u8,
    /// 另一张图与基准图比例不同时的适配方式
    #[arg(long, value_enum, default_value = "cover")]
    fit: FitArg,
    /// 以哪张图作为输出尺寸基准
    #[arg(long, value_enum, default_value = "surface")]
    base: BaseArg,
    /// 输出最大边长（0 = 原始尺寸）
    #[arg(long, default_value_t = 0)]
    max_side: u32,
    /// 关闭自动对比度
    #[arg(long)]
    no_auto_contrast: bool,
    /// 关闭有序抖动
    #[arg(long)]
    no_dither: bool,
    /// 额外导出白底 / 黑底 / 棋盘格预览图到该目录
    #[arg(long)]
    preview_dir: Option<PathBuf>,
}

#[derive(Args)]
struct PreviewArgs {
    /// 幻影坦克 PNG 路径
    #[arg(long, short = 'i')]
    input: PathBuf,
    /// 预览图输出目录（默认与输入同目录）
    #[arg(long)]
    out_dir: Option<PathBuf>,
}

fn main() {
    if let Err(err) = run() {
        eprintln!("错误：{err:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Generate(args) => run_generate(args),
        Cmd::Preview(args) => run_preview(args),
    }
}

fn run_generate(args: GenerateArgs) -> Result<()> {
    let t0 = std::time::Instant::now();
    let surface = load_rgb(&args.surface)?;
    let hidden = load_rgb(&args.hidden)?;
    println!(
        "表图：{}（{}×{}）",
        args.surface.display(),
        surface.width(),
        surface.height()
    );
    println!(
        "里图：{}（{}×{}）",
        args.hidden.display(),
        hidden.width(),
        hidden.height()
    );

    let opts = Options {
        mode: match args.mode {
            ModeArg::Gray => Mode::Gray,
            ModeArg::ColorSurface => Mode::ColorSurface,
            ModeArg::ColorBalance => Mode::ColorBalance,
            ModeArg::ColorHidden => Mode::ColorHidden,
        },
        threshold: args.threshold,
        fit: match args.fit {
            FitArg::Cover => Fit::Cover,
            FitArg::Stretch => Fit::Stretch,
        },
        size_base: match args.base {
            BaseArg::Surface => SizeBase::Surface,
            BaseArg::Hidden => SizeBase::Hidden,
        },
        max_side: args.max_side,
        auto_contrast: !args.no_auto_contrast,
        dither: !args.no_dither,
        chroma_keep: args.chroma.min(100) as f32 / 100.0,
    };

    let generated = phantom::generate(&surface, &hidden, &opts)?;
    save_rgba_png(&generated.image, &args.out)?;

    let s = &generated.stats;
    let file_size = std::fs::metadata(&args.out).map(|m| m.len()).unwrap_or(0);
    println!(
        "已生成：{}（{}×{}，{:.2} MB，耗时 {} ms）",
        args.out.display(),
        s.width,
        s.height,
        file_size as f64 / 1024.0 / 1024.0,
        t0.elapsed().as_millis()
    );
    println!(
        "alpha：最小 {}，最大 {}，平均 {:.1}；全透明像素 {}，全不透明像素 {}",
        s.alpha_min, s.alpha_max, s.alpha_mean, s.transparent_pixels, s.opaque_pixels
    );

    if let Some(dir) = &args.preview_dir {
        let stem = args
            .out
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("phantom");
        write_previews(&generated.image, dir, stem)?;
    }
    Ok(())
}

fn run_preview(args: PreviewArgs) -> Result<()> {
    let img = image::ImageReader::open(&args.input)
        .with_context(|| format!("无法打开图片：{}", args.input.display()))?
        .with_guessed_format()
        .with_context(|| format!("无法识别图片格式：{}", args.input.display()))?
        .decode()
        .with_context(|| format!("无法解码图片：{}", args.input.display()))?
        .to_rgba8();
    let stats = phantom::analyze(&img);
    println!(
        "{}（{}×{}）alpha：最小 {}，最大 {}，平均 {:.1}",
        args.input.display(),
        stats.width,
        stats.height,
        stats.alpha_min,
        stats.alpha_max,
        stats.alpha_mean
    );
    let dir = args.out_dir.unwrap_or_else(|| {
        args.input
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    });
    let stem = args
        .input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("phantom");
    write_previews(&img, &dir, stem)?;
    Ok(())
}

fn write_previews(img: &image::RgbaImage, dir: &Path, stem: &str) -> Result<()> {
    let white = dir.join(format!("{stem}_white.png"));
    let black = dir.join(format!("{stem}_black.png"));
    let checker = dir.join(format!("{stem}_checker.png"));
    save_rgb_png(&phantom::composite_white(img), &white)?;
    save_rgb_png(&phantom::composite_black(img), &black)?;
    save_rgb_png(&phantom::composite_checker(img, 16), &checker)?;
    println!("预览图：{}", white.display());
    println!("预览图：{}", black.display());
    println!("预览图：{}", checker.display());
    Ok(())
}