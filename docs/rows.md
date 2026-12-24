# 标准单元行与验证  /  Standard-cell rows

## Offline example

Run these commands from the extracted package. In PowerShell, prefix the SiliconForge executables with `.\`. The example is synthetic and requires no EDA host.

```text
siliconforge row-plan examples/physical/row.json
siliconforge row-assemble examples/physical/row.json examples/physical/row-cells.gds buffer-row.gds
siliconforge-viewer buffer-row.gds
python -B scripts/verify_row.py
```

The example fills 64 sites with six buffers, distinct end cells, three taps and four spacers. The planner checks placement and integer geometry. Assembly additionally checks the library, orientation, supply bands and layer labels, preserves the source hierarchy and creates a new GDS file. Both commands return `siliconforge.row-report.v1`. Neither command runs a checker. An explicit master table defines physical roles and site widths. The host must qualify the masters against its LEF and technology documentation.

## 单元行输入

[公开行配置](../examples/physical/row.json) 使用整数 DBU、全局矩形 [左, 下, 右, 上] 和 [层号, 数据类型]。所有层和数值均由本地工艺配置指定。

| 字段 | 行为 |
| --- | --- |
| origin、width、height、site_width、orient | 指定单行站点与 N 或 FS 朝向。die 还须容纳外伸的阱及引脚图形 |
| masters、cells | 明示单元宽度。按列表顺序放置，x 可固定。真实验证工程须固定所有逻辑单元 |
| endcaps、tap、fillers | 使用左右指定单元。Tap 从行起点加 offset 开始，步长 pitch。对每一段空隙精确求解填充组合，无解则拒绝输出 |
| rails | y 采用 N 向局部坐标，FS 自动镜像。check_masters 为 true 时，对用到的每个母单元检查全宽供电几何与同名文本 |
| rails[].strap | 可选同宽上层金属带。layer 是上层，via 是过孔层。cut 指方形边长。offset 从行起点量至第一个孔中心。pitch 为孔距，enclosure 为最小包围，grid 为制造网格 |
| boxes、labels、ports | 指定信号线、标记或端口的全局位置。单行验证沿用固定信号几何 |
| density、via_arrays | 在 window 内按二维 pitch 和 tile 铺设。grid 必须对齐。keepouts 是已含间距的避让矩形，min_tiles 约束最少数量。若工艺要求同层覆盖，可在无障碍 density 窗口声明 cover_datatype。额外覆盖只适用于该指定窗口 |

单行供电只生成并检查指定几何，最终连接以真实 LVS 和 ERC 为准。填充窗口和尺寸来自工艺适配，由外部规则实际测量密度。仅用层面积比例不能替代滑窗密度报告。真实端帽与替代间隔单元应分别记录。缺少专用单元时，工具不会依据名字推断厂方资格。

## 真实验证工程与 Agent

1. 用真实单元和独立参考电路准备 [层次模块配置](implementation.md)。先用 row-assemble 生成基线版图，将该文件及 CDL、层映射、规则文件摘要写入配置。列出工艺实际启用的 ERC 规则名数组 `erc_checks`。
2. 新建 `siliconforge.row-project.v1` 工程。字段 `profile` 和 `library` 是工程目录下的相对路径，`profile_sha256` 固定配置文件。字段 `row` 内嵌基线行配置，包含 `library_sha256`、固定 x、填充单元和启用母单元核对的电源轨。把待插入的 `tap` 对象及 `density` 数组放在工程外层。外层 `well_rules`、`path_rules`、`density_rules` 分别列出允许触发的浮阱、ERC 路径、最小密度规则全名。
3. 在 **Backend → Standard-cell row** 选择工程与新输出目录的父目录。填写授权主机或留空使用本机 Calibre。点击 **Run row agent**。SSH 会向该主机传送版图、参考电路和验证工艺文件。商业验证需要相应许可证。选择 **Open row results** 可打开该工程已有的 row-result.json，不重跑验证。
4. 基线需逐字节匹配。浮阱和路径同时命中时才试插 Tap。仅剩允许的密度规则且 LVS/ERC 通过时才尝试填充。新增规则命中会拒绝该版。若插入 Tap 后仅剩指定密度问题且总数下降，可回到原始基线试一次组合修复，必须三项全通过。规则、工具、参考电路变化或证据不完整时停止选择。最多三轮，每轮保留原始证据，禁止自动豁免。
5. 每个 trial-N 包含 row.json、build.json、layout.gds 和 verification。选择 **Review** 核对原始报告与版图。人工决策独立记录，任何检查均不自动授权发布。

```text
siliconforge row-flow PROJECT.json NEW_RUN_DIR [--eda-host USER@HOST]
siliconforge mcp --row-project PROJECT.json NEW_RUN_DIR [--eda-host USER@HOST]
siliconforge-viewer --row-project PROJECT.json --row-result NEW_RUN_DIR/row-result.json
```

MCP exposes only `build_status` and the one-shot `run_row_flow` in this mode. Both take an empty object. The host chooses the project, output and optional SSH destination before startup. Reopen a matching result in the desktop app to inspect all trials. The selected layout remains a review candidate. Generic RTL synthesis, clock and timing closure, multi-row power planning and chip-wide fill are separate development tasks.
