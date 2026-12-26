# 幻影坦克图片生成器（phantom-tank）

**纯 CPU · Rust** 实现的“幻影坦克”图片生成器：把两张图合成为**同一张透明 PNG**——放在白底 / 浅色界面上看到的是**表图**，放在黑底 / 深色界面上看到的是**里图**。

- 桌面 GUI：`target\release\phantom-tank.exe`（eframe / egui，中文界面）
- 命令行工具：`target\release\phantom-tank-cli.exe`
- 算法库：`phantom_tank`（`src/phantom.rs`，含 7 个单元测试）

![GUI 载入两张图后的界面](assets/demo/gui_shot_loaded.png)

## 效果演示

演示素材在 `assets/demo/`：

| 输入 | 说明 |
| --- | --- |
| `surface_cat.png` | 表图：草地上的橘白小猫（2048×2048） |
| `hidden_ghost.png` | 里图：纯黑底白字“今晚吃什么”+ 小幽灵（2048×2048） |
| `hidden_flower.png` | 里图：纯黑底霓虹渐变花（2048×2048，用于演示彩色模式） |

| 生成的幻影坦克 PNG | 白底看（表图） | 黑底看（里图） | 透明图层 |
| --- | --- | --- | --- |
| `demo_phantom_gray.png`（灰度） | 浅灰橘猫 | 灰色“今晚吃什么”+ 幽灵 | 棋盘格 |
| `demo_phantom_flower_color.png`（彩色） | 猫的明暗 + 花的色度 | 彩色霓虹花（约暗 50%） | 棋盘格 |

白底 / 黑底 / 棋盘格三种合成预览图在 `assets/demo/preview/`（1200px 缩略图在 `preview/thumbs/`）。

## 原理

看图软件把透明 PNG 叠到背景上时，按普通 alpha 混合：

\[
\text{显示} = \alpha \cdot C + (1 - \alpha) \cdot B
\]

同一像素 \(C\)（颜色）、\(\alpha\)（不透明度）要同时满足白底 \(W\) 与黑底 \(H\) 两种显示结果：

\[
W = \alpha C + 255(1-\alpha),\qquad H = \alpha C
\]

两式相减直接得到：

\[
\alpha = 255 - (W - H),\qquad C = \operatorname{round}\!\left(\frac{H \cdot 255}{\alpha}\right)
\]

实现时把表图像素映射到 \([\text{T}, 255]\)、里图像素映射到 \([0, \text{T}]\)（\(\text{T}\) = 分离阈值，默认 128），就能在**保留两张原图对比度**的前提下把差值塞进 \(\alpha\)。

- **灰度模式（经典）**：表图 / 里图都按亮度处理，白底与黑底都能**精确**还原。
- **彩色模式（里图真彩）**：每像素只有 1 个 \(\alpha\) 和 1 组 RGB，所以白底与黑底的**色度必然相同**——取 \(d=\min(\max_c(W_c-H_c),\;255-\max_c H_c)\)，黑底精确还原里图颜色；白底表图保留明暗结构与边缘，但颜色会跟随里图（里图是灰度图时，白底表图也会变成灰度）。这是单张透明 PNG 的数学上限，不是实现缺陷。

## 功能

**GUI（`phantom-tank.exe`）**

- 左侧分三步：1 · 选择图片（表图 / 里图，可“交换表图与里图”，支持拖放文件，第一张→表图、第二张→里图）；2 · 生成参数；3 · 输出（固定在左栏底部，随时可见“保存幻影坦克 PNG…”）
- 支持格式：PNG / JPG / JPEG / WebP / BMP / GIF
- 参数：分离模式（灰度经典 / 彩色里图真彩）、分离阈值 T（0–255）、尺寸适配（`cover` 等比裁剪铺满 / `stretch` 拉伸）、尺寸基准（表图 / 里图）、最大边长（只缩不放，0 = 原尺寸）、自动对比度、8×8 Bayer 有序抖动、保存时同时导出白底 / 黑底预览图
- 右侧实时三卡预览：**白底预览 · 表图** / **黑底预览 · 里图** / **透明图层（棋盘格）**，改任意参数即时重算（预览最长边 960px）
- 保存对话框默认文件名 `<表图名>_幻影坦克.png`，保存后可一键“打开所在文件夹”

**CLI（`phantom-tank-cli.exe`）**

- `generate`：由表图 + 里图生成幻影坦克 PNG，并打印输出尺寸 / 文件大小 / 耗时 / α 统计
- `preview`：把已有幻影坦克 PNG 叠到白底 / 黑底 / 棋盘格导出三张预览图

**算法**

- `rayon` 按行并行；2048×2048 两张图生成耗时约 0.45 s（单机 CPU）
- 自动对比度：按亮度 0.5% / 99.5% 分位拉伸，同一组 lo/hi 应用于三通道
- 有序抖动：8×8 Bayer 矩阵，±0.5 级扰动，缓解渐变色阶处的色带
- 尺寸适配：`cover` 等比缩放 + 居中裁剪，`stretch` 直接拉伸；`max_side` 只缩不放

## 快速使用

### 方式一：直接运行现有构建

```
D:\sgames\phantom-tank\target\release\phantom-tank.exe
```

也可以把两张图作为参数传入（第一张表图、第二张里图），或把图片直接拖进窗口：

```
phantom-tank.exe surface_cat.png hidden_ghost.png
```

### 方式二：命令行生成

```powershell
cd D:\sgames\phantom-tank

# 灰度经典模式：白底 = 橘猫，黑底 = “今晚吃什么”+ 幽灵
.\target\release\phantom-tank-cli.exe generate `
  --surface assets\demo\surface_cat.png `
  --hidden  assets\demo\hidden_ghost.png `
  --out     assets\demo\demo_phantom_gray.png `
  --preview-dir assets\demo\preview

# 彩色模式（里图真彩）：黑底 = 彩色霓虹花
.\target\release\phantom-tank-cli.exe generate `
  --surface assets\demo\surface_cat.png `
  --hidden  assets\demo\hidden_flower.png `
  --out     assets\demo\demo_phantom_flower_color.png `
  --mode color

# 给任意一张幻影坦克 PNG 导出白底 / 黑底 / 棋盘格预览
.\target\release\phantom-tank-cli.exe preview --input assets\demo\demo_phantom_gray.png --out-dir assets\demo\preview
```

### `generate` 参数

| 参数 | 默认值 | 说明 |
| --- | --- | --- |
| `--surface <PATH>` | 必填 | 表图（白底 / 浅色背景上看到的图） |
| `--hidden <PATH>` | 必填 | 里图（黑底 / 深色背景上看到的图） |
| `-o, --out <PATH>` | 必填 | 输出的幻影坦克 PNG 路径 |
| `--mode <gray\|color>` | `gray` | 灰度经典 / 彩色里图真彩 |
| `--threshold <0-255>` | `128` | 分离阈值：越小表图越清晰，越大里图越清晰 |
| `--fit <cover\|stretch>` | `cover` | 另一张图与基准图比例不同时的适配方式 |
| `--base <surface\|hidden>` | `surface` | 以哪张图作为输出尺寸基准 |
| `--max-side <N>` | `0` | 输出最大边长，0 = 原始尺寸；只缩不放 |
| `--no-auto-contrast` | — | 关闭自动对比度 |
| `--no-dither` | — | 关闭有序抖动 |
| `--preview-dir <DIR>` | — | 额外导出白底 / 黑底 / 棋盘格预览图 |

## 应用图标

<img src="assets/icon.png" width="128" alt="应用图标">

图标与程序主题一致——圆角徽章对半切开：左半是明亮的浅色和橘白小猫（白底看到的表图），右半是深藏青和发光小幽灵（黑底看到的里图）。

- `assets/icon_master.png`：1024×1024 RGBA 透明底母版（纳入版本管理）
- `scripts/gen_icon.py`：由母版生成 `assets/icon.png`（512）、`assets/icon.ico`（16/24/32/48/64/128/256 多尺寸）与 `assets/icon_128.rgba`（egui 窗口图标）
- `build.rs`：用 `winresource` 把 `icon.ico` 与版本信息写入 Windows 可执行文件资源（资源管理器 / 桌面快捷方式 / 任务栏）
- `src/main.rs`：`ViewportBuilder::with_icon` 加载 `icon_128.rgba` 作为窗口图标

改了图标母版后重新生成：`python scripts/gen_icon.py`，再 `cargo build --release --offline`。

## 构建与测试

环境：Rust 1.99（edition 2024），Windows。项目内 `.cargo/config.toml` 已配置 rsproxy 稀疏源，依赖版本已锁定在 `Cargo.lock`。`build.rs` 依赖 `winresource` 与 Windows SDK 的 `rc.exe` 编译图标资源。

```powershell
$env:PATH = "C:\Users\huanh\.cargo\bin;" + $env:PATH
cd D:\sgames\phantom-tank

cargo build --release --offline      # 产出 target\release\phantom-tank.exe 与 phantom-tank-cli.exe
cargo test  --lib     --offline      # 7 个单元测试：灰度精确还原、彩色黑底精确、α 一致性、尺寸规则、PNG roundtrip 等
```

依赖：`eframe 0.38`（glow 后端）、`image 0.25`（png / jpeg / webp / bmp / gif）、`rayon`、`clap`、`rfd`、`anyhow`。release 开启 `lto = "thin"` + `strip`。

## 项目结构

```
D:\sgames\phantom-tank
├─ Cargo.toml / Cargo.lock / .cargo\config.toml
├─ build.rs                  把 assets\icon.ico 与版本信息嵌入 Windows exe 资源
├─ scripts\gen_icon.py       由图标母版生成 icon.png / icon.ico / icon_128.rgba
├─ src
│  ├─ lib.rs                 导出 io / phantom 模块
│  ├─ phantom.rs             核心算法：生成、合成预览、α 统计、尺寸适配、单元测试
│  ├─ io.rs                  图片读取 / PNG 保存
│  ├─ main.rs                GUI 入口（解析命令行图片参数、加载窗口图标）
│  ├─ bin\phantom-tank-cli.rs  CLI 入口（generate / preview）
│  └─ ui
│     ├─ theme.rs            浅色主题配色、中文字体注册（微软雅黑）、文本样式
│     └─ app.rs              GUI：左侧三步控制栏 + 右侧三卡实时预览 + 拖放 + 保存
├─ assets
│  ├─ icon_master.png        1024×1024 图标母版（透明底）
│  ├─ icon.png / icon.ico / icon_128.rgba  图标产物
│  └─ demo                  演示素材、界面截图（演示输出与 preview 不入库，可用 CLI 重新生成）
└─ target\release            已编译的可执行文件
```

## 注意事项

1. **接收方必须按“带透明通道的 PNG”打开**。转成 JPG、被聊天软件压缩、或被图床重新编码成不透明图，效果都会消失。
2. 是否“变身”取决于看图软件 / 网页 / 聊天窗口的**背景色**：浅色主题看到表图，深色主题看到里图；把图片拖到纯白或纯黑画布上可以稳定查看两面。
3. 灰度模式建议表图偏亮、里图偏暗（里图本身就是黑底白字效果最好），阈值 128 起步，想哪一面更清楚就把阈值往哪一面调。
4. 彩色模式的色度限制见上文“原理”，需要两边都保色请使用灰度模式。
5. 临时 / 测试输出一律写在项目目录内（如 `target\test-out`、`assets\demo`），不向 C 盘写临时文件。

## License

MIT