#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ui;

use eframe::egui;
use std::sync::Arc;

fn main() {
    if let Err(err) = run() {
        let _ = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("幻影坦克图片生成器 启动失败")
            .set_description(format!("{err:#}"))
            .set_buttons(rfd::MessageButtons::Ok)
            .show();
    }
}

fn run() -> anyhow::Result<()> {
    let viewport = egui::ViewportBuilder::default()
        .with_title("幻影坦克图片生成器")
        .with_app_id("phantom-tank")
        .with_inner_size([1200.0, 860.0])
        .with_min_inner_size([1080.0, 740.0])
        .with_icon(load_icon());
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let initial_files: Vec<std::path::PathBuf> = std::env::args_os()
        .skip(1)
        .map(std::path::PathBuf::from)
        .collect();
    eframe::run_native(
        "幻影坦克图片生成器",
        options,
        Box::new(move |cc| {
            ui::theme::install(&cc.egui_ctx);
            Ok(Box::new(ui::app::App::new(cc, initial_files)))
        }),
    )
    .map_err(|err| anyhow::anyhow!("无法启动图形界面：{err}"))?;
    Ok(())
}

/// egui 窗口图标（任务栏 / 标题栏 / Alt+Tab）：128×128 原始 RGBA，由 scripts/gen_icon.py 生成。
fn load_icon() -> Arc<egui::IconData> {
    const ICON_RGBA: &[u8] = include_bytes!("../assets/icon_128.rgba");
    Arc::new(egui::IconData {
        rgba: ICON_RGBA.to_vec(),
        width: 128,
        height: 128,
    })
}