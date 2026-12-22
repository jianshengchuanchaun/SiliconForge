# SiliconForge

**Native Rust GDSII viewer and lightweight layout editor for Windows and Linux.**

[Download](https://github.com/jianshengchuanchaun/SiliconForge/releases) · [Builds](https://github.com/jianshengchuanchaun/SiliconForge/actions/workflows/desktop.yml) · [CLI reference](commands.json) · [Validation](VALIDATION.md) · [MIT](LICENSE)

Open a GDSII file, explore cells and layers, measure distances, draw boxes, move or delete selected geometry, and write a new GDSII file. The desktop app works locally without Python, a license server, or an internet connection. KLayout is used independently in compatibility tests. This is an independent project with a limited GDSII subset.

![SiliconForge showing a synthetic hierarchical layout](docs/viewer.png)

## 快速开始

从 [Releases](https://github.com/jianshengchuanchaun/SiliconForge/releases) 下载对应的 x86-64 压缩包，完整解压。首次启动加载 [合成演示版图](examples/array-core.gds)。可以直接拖入 GDS 文件，也可以用 Open 或 Ctrl+O 打开。启动 New 创建空白 TOP 单元，默认每 DBU 为 1 nm。

- **Windows** · Double-click `siliconforge-viewer.exe`. The second program `siliconforge.exe` is the command-line tool.
- **Linux** · Run `./siliconforge-viewer` from the extracted directory in an X11 or Wayland desktop. The Linux bundle targets Ubuntu 24.04 x86-64 and compatible environments. File dialogs use [XDG Desktop Portal](https://docs.rs/rfd/0.15.4/rfd/). You can also run `./siliconforge-viewer examples/matrix.gds` directly.
- **Graphics** · The viewer uses egui with OpenGL. Headless scripts can use the CLI.

| 操作 / Action | 使用方法 |
| --- | --- |
| 查看 | 滚轮以指针为中心缩放。中键或右键拖动平移。H 开启左键平移，F 适配窗口，G 开关网格。 |
| Cell | 从左栏筛选并切换单元。V 选取当前层次的对象。双击引用或选中后按 Enter 进入子单元。修改子单元会影响全部引用位置。 |
| Layers | 勾选显示，点击色块改变颜色，点击层号选择绘制层。Solo 隔离当前层，All 恢复显示，+ 设定新层号与 datatype。 |
| Ruler | 按 R，依次点起点和终点，读取距离及 X、Y 分量。Esc 清除。 |
| Box | 按 B，点击两个对角点。Snap 设置 DBU 吸附步长。 |
| Move / Delete | 按 V 选中对象，再按 M 点参考点和目标点。Delete 删除选中对象。选中阵列时操作整条阵列。 |
| Undo / Redo | Ctrl+Z 撤销，Ctrl+Y 或 Ctrl+Shift+Z 重做。 |
| Save copy | Ctrl+S，指定尚不存在的新文件。保护原文件，写出前执行内存往返检查。 |

## CLI

Run from an extracted bundle. On Windows, prefix each command with `.\\` and use the `.exe` suffix.

```sh
./siliconforge inspect examples/matrix.gds
./siliconforge inspect --details examples/tagged.gds
./siliconforge roundtrip examples/matrix.gds matrix-copy.gds
./siliconforge add-box examples/tagged.gds edited.gds MARK 44 8 -10 -15 50 65
```

`add-box` 参数依次为源文件、新文件、单元名、层号、datatype、最小 X/Y 和最大 X/Y。坐标使用整数 DBU。摘要中的 local 字段只统计本层，occurrences 包含整个引用子树。仅在明确指定 `--details` 时输出完整本地对象。失败会向标准错误输出 JSON 并返回非零退出码。

## Build from source

Use recent stable Rust and a native linker. Windows users can use the standard MSVC toolchain and Visual Studio C++ Build Tools. On Ubuntu install `build-essential pkg-config libx11-dev libxi-dev libxrandr-dev libxcursor-dev libwayland-dev libxkbcommon-dev libgl1-mesa-dri`. See [CI](https://github.com/jianshengchuanchaun/SiliconForge/blob/main/.github/workflows/desktop.yml) for the build steps.

```sh
cargo build --workspace --release --locked
cargo run -p sf-viewer --release --locked -- examples/array-core.gds
cargo run -p sf-cli --locked -- inspect examples/matrix.gds
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

For the independent checks, build the debug CLI with `cargo build -p sf-cli --locked`, install `klayout==0.30.14` in a Python 3.12 environment and run `python scripts/verify_klayout.py`. See [architecture](ARCHITECTURE.md) and [roadmap](ROADMAP.md).

## 当前支持范围

| 对象 | v0.3.0 行为 |
| --- | --- |
| GDSII | v600，正的规范 REAL8 单位，可打印 ASCII 名称。保留时间、单位、层号和类型。 |
| BOUNDARY | 单条 XY 闭合轮廓，支持三角形、凹多边形和斜边。轴对齐矩形单独存储。检测未闭合、零边长及零有向面积，未做完整自相交或孔洞拓扑验证。 |
| PATH | 至少两个点，保留可选宽度及其符号。端型支持 0 平端、1 圆端、2 半宽延长和 4 自定义两端延伸。 |
| TEXT | 文本、锚点、文字类型、对齐与字体位、可选线型和线宽、变换。支持 ASCII 和有效 UTF-8 字符串，拒绝内嵌 NUL。 |
| SREF / AREF | 相对旋转、X 轴镜像、正等比缩放、平移。阵列支持单行、斜向和嵌套，行列取值 1 至 32767。非整数步距保留原始端点。 |
| 属性 | 保留各图元及引用的 PROPATTR 和 PROPVALUE 配对。支持同编号多值，保持每个对象内部的属性顺序。 |

输出可能重新排列单元与不同类别的图元，并规范矩形顶点顺序，因此文件哈希可以变化。输入文件整体读入内存。绝对角度和绝对缩放标志、ELFLAGS、PLEX、BOX、NODE、分段 XY、ENDLIB 后填充等仍在支持范围外，遇到这些数据会报错。尚未验证商业全芯片兼容性，也未实现 DRC、LVS、OASIS 或完整的工艺规则支持。

桌面显示用于浏览。文字按可读字体预览，镜像字形、路径拐角和复杂斜边的屏幕表示可能与掩模轮廓不同。估算边界通过 `bbox_estimated` 标注。每帧设置遍历预算和层次深度上限，达到上限时会显示警告，可能只展示部分内容。保存使用完整设计数据。编辑适合小型到中型样例，当前采用整份快照做校验和撤销。

## License

SiliconForge source and the original synthetic examples are provided under the [MIT license](LICENSE). Third-party libraries retain their respective licenses. KLayout is a separate verification tool and is not included in the native executables.
