# 幻影坦克图片生成器（phantom-tank）

**纯 CPU · Rust** 实现的“幻影坦克”图片生成器：把两张图合成为**同一张透明 PNG**——放在白底 / 浅色界面上看到的是**表图**，放在黑底 / 深色界面上看到的是**里图**。

- 桌面 GUI：`target\release\phantom-tank.exe`（eframe / egui，中文界面）
- 命令行工具：`target\release\phantom-tank-cli.exe`
- 算法库：`phantom_tank`（`src/phantom.rs`，含 12 个单元测试）

![GUI 载入两张图后的界面](assets/demo/gui_shot_loaded.png)

## 效果演示

演示素材在 `assets/demo/`：

| 输入 | 说明 |
| --- | --- |
| `surface_cat.png` | 表图：草地上的橘白小猫（2048×2048） |
| `hidden_ghost.png` | 里图：纯黑底白字“今晚吃什么”+ 小幽灵（2048×2048） |
| `hidden_flower.png` | 里图：纯黑底霓虹渐变花（2048×2048，用于演示“彩色·里图”） |

| 生成的幻影坦克 PNG | 模式 | 白底看（表图） | 黑底看（里图） |
| --- | --- | --- | --- |
| `demo_phantom_surface.png` | 彩色·表图（默认） | 明亮、保色的橘猫 | 里图明暗 + 表图色相：“今晚吃什么”+ 幽灵清晰；暗处是暗色猫影（只剩不可避免的色度，无灰底） |
| `demo_phantom_surface_keep50.png` | 彩色·表图 + 保色 50% | 橘猫颜色变淡 | 猫影明显变暗变淡（黑底更干净），文字仍清晰 |
| `demo_phantom_surface_flower.png` | 彩色·表图（默认） | 明亮、保色的橘猫 | 花朵轮廓（亮部）被表图色相染成橘白色 |
| `demo_phantom_balance_flower.png` | 彩色·均衡 | 橘猫 + 霓虹花的淡彩叠加 | 彩色霓虹花（保留自己的粉/青/绿色相，混入一部分猫色） |
| `demo_phantom_gray.png` | 灰度经典 | 浅灰橘猫 | 灰色“今晚吃什么”+ 幽灵，黑底完全干净 |
| `demo_phantom_color_hidden.png` | 彩色·里图 | 灰底 + 花的色度（猫只剩剪影） | 彩色霓虹花（约暗 50%） |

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

### 彩图模式为什么会“互相影响”，能解决吗？

不能无损解决——这是单张透明 PNG 的数学上限。同一像素只有 4 个字节（R、G、B、α），白底结果 \(W\) 与黑底结果 \(H\) 满足

\[
W - H = 255(1-\alpha)\cdot(1,1,1)
\]

即三个通道的差是**同一个灰度值**，所以：

- \(W\) 与 \(H\) 的**色度（色相 + 饱和度）必然完全相同**：白底表图有多彩，黑底同一位置就带同样多的色度影子；
- 里图纯黑的地方色度为 0 → 表图在那里只能是灰阶；表图越鲜艳 → 黑底色度影子越明显；
- 里图越亮 → 它占掉越多“亮度预算”，白底表图就越被提亮、压淡。

因此只能在「表图鲜艳」与「黑底干净」之间取舍、并让影子尽量暗，而做不到两张图各自保留原色。工具据此提供四种模式和一条滑杆：

- **灰度经典（`gray`）**：表图 / 里图都按亮度处理，白底与黑底都能**精确**还原（无彩色，黑底最干净）。
- **彩色·表图（`color-surface`，默认）**：共享色度取表图 `c = S − Y_S`，优先保表图：
  - 白底：\(Y_W = T + (255-T)Y_S/255\)，\(W = Y_W + k\cdot c\)——色相不变，饱和度取白底不溢出的最大比例；
  - 黑底：\(H = Y_H + k\cdot c\)，\(Y_H = yh_{\min} + v\cdot(Y_W - yh_{\min})\)，其中 \(v = \max_c H_c/255\) 是里图亮度，\(yh_{\min} = k\cdot(\text{表图最深通道低于亮度的幅度})\) 是**刚好托住所保留色度**的最小亮度（最深通道落到 0）；
  - \(k = \min\!\big(1,\ (255-Y_W)/m_{\text{pos}},\ T/m_{\text{neg}}\big)\cdot\text{保色强度}\)，\(m_{\text{pos}} = \max_c S_c - Y_S\)，\(m_{\text{neg}} = Y_S - \min_c S_c\)；
  - 结果：白底表图明亮保色；黑底里图 = 里图明暗 + 表图色相。里图暗处**没有额外灰底**，影子亮度已是“托住表图这份色度”的理论下限（比早期固定 \(F=T/2\) 灰底的版本暗约 40%，且白底饱和度高约 10%）。里图越亮（\(v\to1\)）两底越接近同一张图。
- **彩色·均衡（`color-balance`）**：两张都是彩图时用。共享色度按里图亮度加权混合：

  \[
  c = (1-\beta)\,c_S + \beta\,c_H,\qquad \beta = 0.5\,v
  \]

  里图暗处色度全归表图（表图保持最艳、与「彩色·表图」完全一致）；里图亮且带彩处（如黑底上的霓虹花）分走最多一半色度。于是黑底能显出里图自己的粉 / 青 / 绿，而不是被表图染成一片橘白；代价是白底表图在那些亮彩处会带一点里图的淡彩。亮度分配与「彩色·表图」相同。
- **彩色·里图（`color-hidden`）**：反过来保里图——取 \(d=\min(\max_c(W_c-H_c),\;255-\max_c H_c)\)，黑底精确还原里图颜色；白底表图保留明暗结构与边缘，但颜色随里图。
- **保色强度（`--chroma 0..100`，GUI 滑杆，默认 100%）**：直接给共享色度乘比例，是「表图鲜艳 ↔ 黑底干净」的连续旋钮：调低 → 白底变淡、黑底色度影子同步变淡；0% → 两张都无彩、黑底完全干净（里图明暗对比仍在）。对 `gray` / `color-hidden` 无效。

> 一句话选型：想让**白底（大多数聊天 / 网页默认浅色背景）**看到彩色原图，用默认的“彩色·表图”；里图本身是黑底白字 / 剪影时它效果最自然（嫌黑底色影重就把保色强度往下拉）；两张都是彩图、希望黑底也能认出里图颜色，用“彩色·均衡”；想让深色界面里露出精确的彩色里图，用“彩色·里图”；要两张都精确还原（但无彩色）用“灰度经典”。

## 功能

**GUI（`phantom-tank.exe`）**

- 左侧分三步：1 · 选择图片（表图 / 里图，可“交换表图与里图”，支持拖放文件，第一张→表图、第二张→里图）；2 · 生成参数；3 · 输出（固定在左栏底部，随时可见“保存幻影坦克 PNG…”）
- 支持格式：PNG / JPG / JPEG / WebP / BMP / GIF
- 参数：分离模式（**彩色·表图**（默认）/ 彩色·均衡 / 彩色·里图 / 灰度经典）、保色强度 0–100%（仅彩色·表图 / 彩色·均衡显示；越低表图越淡、黑底越干净）、分离阈值 T（0–255）、尺寸适配（`cover` 等比裁剪铺满 / `stretch` 拉伸）、尺寸基准（表图 / 里图）、最大边长（只缩不放，0 = 原尺寸）、自动对比度、8×8 Bayer 有序抖动、保存时同时导出白底 / 黑底预览图
- 右侧实时三卡预览：**白底预览 · 表图** / **黑底预览 · 里图** / **透明图层（棋盘格）**，改任意参数即时重算（预览最长边 960px）
- **大图预览浮层**：点击任意预览卡或右上角「放大预览 · 对比」，弹出最长边 2048px 的高清浮层（见下文“大图预览”）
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

# 默认模式「彩色·表图」：白底 = 彩色橘猫，黑底 = “今晚吃什么”+ 幽灵（带表图色相，暗处只剩纯色度影子）
.\target\release\phantom-tank-cli.exe generate `
  --surface assets\demo\surface_cat.png `
  --hidden  assets\demo\hidden_ghost.png `
  --out     assets\demo\demo_phantom_surface.png `
  --preview-dir assets\demo\preview

# 同上但保色强度 50%：表图颜色变淡、黑底色影同步变淡（黑底更干净）
.\target\release\phantom-tank-cli.exe generate `
  --surface assets\demo\surface_cat.png `
  --hidden  assets\demo\hidden_ghost.png `
  --out     assets\demo\demo_phantom_surface_keep50.png `
  --chroma 50 --preview-dir assets\demo\preview

# 彩色·均衡：两张都是彩图（猫 + 霓虹花）时，黑底保留花的粉/青/绿，白底猫也基本保色
.\target\release\phantom-tank-cli.exe generate `
  --surface assets\demo\surface_cat.png `
  --hidden  assets\demo\hidden_flower.png `
  --out     assets\demo\demo_phantom_balance_flower.png `
  --mode color-balance --preview-dir assets\demo\preview

# 灰度经典模式：两张都按灰度精确还原
.\target\release\phantom-tank-cli.exe generate `
  --surface assets\demo\surface_cat.png `
  --hidden  assets\demo\hidden_ghost.png `
  --out     assets\demo\demo_phantom_gray.png `
  --mode gray --preview-dir assets\demo\preview

# 彩色·里图模式：黑底 = 彩色霓虹花（白底则只剩灰度和花的色度）
.\target\release\phantom-tank-cli.exe generate `
  --surface assets\demo\surface_cat.png `
  --hidden  assets\demo\hidden_flower.png `
  --out     assets\demo\demo_phantom_color_hidden.png `
  --mode color-hidden --preview-dir assets\demo\preview

# 给任意一张幻影坦克 PNG 导出白底 / 黑底 / 棋盘格预览
.\target\release\phantom-tank-cli.exe preview --input assets\demo\demo_phantom_surface.png --out-dir assets\demo\preview
```

### `generate` 参数

| 参数 | 默认值 | 说明 |
| --- | --- | --- |
| `--surface <PATH>` | 必填 | 表图（白底 / 浅色背景上看到的图） |
| `--hidden <PATH>` | 必填 | 里图（黑底 / 深色背景上看到的图） |
| `-o, --out <PATH>` | 必填 | 输出的幻影坦克 PNG 路径 |
| `--mode <color-surface\|color-balance\|color-hidden\|gray>` | `color-surface` | 彩色·表图（默认）/ 彩色·均衡 / 彩色·里图 / 灰度经典（别名：`surface`/`color`→`color-surface`，`balance`→`color-balance`，`hidden`→`color-hidden`） |
| `--chroma <0-100>` | `100` | 彩色保色强度（%）：越低表图越淡、黑底越干净；`0` = 两张都无彩（对 `gray` / `color-hidden` 无效） |
| `--threshold <0-255>` | `128` | 分离阈值：越小表图越清晰，越大里图越清晰 |
| `--fit <cover\|stretch>` | `cover` | 另一张图与基准图比例不同时的适配方式 |
| `--base <surface\|hidden>` | `surface` | 以哪张图作为输出尺寸基准 |
| `--max-side <N>` | `0` | 输出最大边长，0 = 原始尺寸；只缩不放 |
| `--no-auto-contrast` | — | 关闭自动对比度 |
| `--no-dither` | — | 关闭有序抖动 |
| `--preview-dir <DIR>` | — | 额外导出白底 / 黑底 / 棋盘格预览图 |

## 大图预览（缩放 / 对比）

![大图预览浮层：白底 | 黑底对比](assets/demo/gui_shot_zoom_compare.png)

点击任意预览卡（白底 / 黑底卡默认进「对比」视图，透明图层卡默认进「透明图层」视图），或点右上角的 **放大预览 · 对比** 按钮，即可打开大图预览浮层。浮层按需生成最长边 2048px 的高清合成纹理，不会拖慢平时的 960px 实时预览。

| 操作 | 效果 |
| --- | --- |
| 滚轮 / 触控板滚动 | 以指针所在位置为锚点缩放（20%–2400%） |
| 鼠标按住拖动 | 放大后平移画面（移到边即停，不会拖丢） |
| 左右拖动白底｜黑底分隔线上的圆钮（或把指针移到线附近，光标变成 ↔） | 移动分界线，任选比例同屏对比白底表图与黑底里图 |
| 双击画布 / 「适应窗口」按钮 | 复位为整张图适应窗口 |
| 顶部标签「对比 / 白底 / 黑底 / 透明图层」 | 切换白底｜黑底对比、单看白底、单看黑底、单看透明棋盘格 |
| 「− / 百分比 / +」「1:1」「适应窗口」 | 工具栏缩放控制；`1:1` 按 100% 原始像素显示 |
| `Esc` / 右上角「×」/ 点击面板外遮罩 | 关闭浮层 |

各视图画布底色：对比 = 深色、白底 = 浅灰白、黑底 = 近黑、透明图层 = 浅灰（棋盘格单元 24px）。输入或参数变化后会重新生成高清纹理。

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
cargo test  --lib     --offline      # 12 个单元测试：灰度精确还原、表图真彩公式与保色、保色强度取舍、均衡分色、彩色里图精确、α 一致性、尺寸规则、PNG roundtrip 等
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
3. 灰度经典模式建议表图偏亮、里图偏暗（里图本身就是黑底白字效果最好），阈值 128 起步，想哪一面更清楚就把阈值往哪一面调。
4. 彩色模式无法同时保留两张图各自的颜色（白底 \(W\) 与黑底 \(H\) 的色度必然相同是单张透明 PNG 的数学上限）：默认“彩色·表图”优先保表图原色，黑底里图 = 明暗 + 表图色相（暗处只剩纯色度影子、无灰底）；嫌黑底影子重，把“保色强度”调低即可连续变淡（两图都是彩图时改用“彩色·均衡”能各保一部分本色）；“彩色·里图”相反，优先保里图。里图本身是黑底白字 / 剪影时，用默认“彩色·表图”效果最自然。
5. 临时 / 测试输出一律写在项目目录内（如 `target\test-out`、`assets\demo`），不向 C 盘写临时文件。

## License

MIT