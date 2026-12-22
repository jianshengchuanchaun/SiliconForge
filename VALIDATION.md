# SiliconForge v0.3.0 验证

## 本地验证

Windows x86-64，Rust Stable 1.97.1 GNU，Rust LLD，Python 3.12，klayout.db 0.30.14。已构建 debug 和 release，运行格式检查、Clippy 全目标检查及工作区测试。37 项 Rust 测试通过。Windows 原生 OpenGL 窗口已打开并生成 [应用截图](docs/viewer.png)。实际托管构建结果见 [GitHub Actions](https://github.com/jianshengchuanchaun/SiliconForge/actions/workflows/desktop.yml)。

| 模块 | 通过 | 覆盖 |
| --- | ---: | --- |
| sf-core | 6 | 层次、溢出、正交方向和变换精度 |
| sf-gds | 22 | 记录解析、几何往返、属性、阵列、损坏数据、编辑、撤销、重做、越界拒绝 |
| sf-cli | 4 | JSON 摘要、明细、错误、禁止覆盖 |
| sf-viewer | 5 | 缩放锚点、非矩形点选、层次变换、绘制与可见性、编辑操作 |

## 独立 GDSII 核对

[验证脚本](scripts/verify_klayout.py) 对 5 份合成设计重新导出，用 KLayout 比较输入、输出和 Rust 明细。除了几何层的递归 XOR，还核对层次、阵列向量、角度、镜像、缩放、图元、文字、属性、边界和计数。额外比较规范化后的原始记录。详见 [机器可读报告](examples/klayout-report.json)。

| 文件 | 核对内容 | 空 XOR 组数 |
| --- | --- | --- |
| [pair](examples/pair.gds) | 前向引用、负坐标 | 4 / 4 |
| [matrix](examples/matrix.gds) | 凹多边形、四种端型、文字、8 种正交方向、嵌套和斜向阵列 | 6 / 6 |
| [angles](examples/angles.gds) | 45° 镜像、约 −30° 和 1.5 倍缩放、斜向路径 | 4 / 4 |
| [tagged](examples/tagged.gds) | 7 个属性和单排阵列 | 4 / 4 |
| [array-core](examples/array-core.gds) | 桌面程序内置的 3 个单元和 830 个图元出现位置 | 18 / 18 |

36 组递归 XOR 为空，29 组有非零原始面积，7 组为空层对照。另用 CLI 向 tagged 中的 MARK 添加一个矩形，KLayout 读回时该单元增加一个本地图元，PINS 递归新增 5 个，原有对象和属性保持一致。

## 边界

几何一致性只涵盖上述样例。桌面预览不作为工艺验证依据。DRC 和 LVS 均为 NOT_RUN。斜向路径、非正交变换、分数步距的估算边界以及不支持的格式见 [README](README.md)。文件记录参考 [GDSII 语法](https://boolean.klaasholwerda.nl/interface/bnf/gdsformat.html) 及 [维也纳工业大学的说明](https://www.iue.tuwien.ac.at/phd/minixhofer/node52.html)。

## 依赖

Rust 依赖锁定在 [Cargo.lock](Cargo.lock)。桌面端使用 [eframe 0.31.1](https://docs.rs/eframe/0.31.1/eframe/)、[rfd 0.15.4](https://docs.rs/rfd/0.15.4/rfd/) 和 [earcutr 0.4.3](https://docs.rs/earcutr/0.4.3/earcutr/)。独立验证脚本使用 [KLayout Python 包](https://pypi.org/project/klayout/0.30.14/)。gdstk 1.0.0 仅用于重建部分合成夹具。KLayout 和 gdstk 均未链接到 Rust 程序中。
