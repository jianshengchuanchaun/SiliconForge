# 层次综合、分区实现与多工况 STA

## v0.15 新增示例

| RTL | 功能 | 边界 |
|---|---|---|
| [pipe32](../examples/rtl/pipe32.v) | 输入寄存、加减、按位与或异或、结果寄存 | 第 N 拍采样，N+1 拍可见，保留低 32 位 |
| [rf32](../examples/rtl/rf32.v) | 32 个 32 位寄存器，两个独立组合读口和一个同步写口 | 同步清零，所有字可写 |
| [fifo16](../examples/rtl/fifo16.v) | 16×32 同步 FIFO，含回绕位 | 按边沿前满空状态禁止写或读。空时数据为零 |
| [rvmini](../examples/rtl/rvmini.v) | 单周期，ADD、ADDI、SUB、AND、OR、XOR、LW、SW、BEQ、JAL，x0 恒零 | 外部取指与数据接口。未实现的指令跳到下一字，未处理异常和未对齐访问 |

发行包内 **Pipelined ALU** 是可离线编译的合成工程。后三个设计提供 RTL 和综合入口，真实库和已签约验证环境不随发行包分发。以下命令在解压目录运行，输出目录需尚未创建。

```sh
siliconforge synth examples/rtl/rf32.v examples/counter/map.json
siliconforge db build examples/rtl/pipe32/project.json pipe
siliconforge db query pipe/db rtl:pipe32.execute.math
siliconforge db query pipe/db clock:0
siliconforge db explore sweep examples/rtl/pipe32/project.json
```

`db explore` 接受 1 到 16 个同设计工程。比较时可改变版图规划、时钟树、缓冲树或输入延迟链。不同工程必须使用相同的 RTL、门映射、单元 GDS、SDC 和时序包摘要。每个 case 具有独立输入快照。成功实现的结果包含 GDS、SPEF 和各工况端点。通道不足等错误保存在 assessment.json，失败候选不参与排序。选中的编号只代表本次时序比较的优选项，仍须通过完整数据库流程复验。

已运行时序分析的多级树工程还可用 `siliconforge db tune DB NEW_DIR 48`。该操作要求已绑定可用的 `repeater_master`。Agent 从 r5 读取实际超限，按测量值与限制值之比排列可修改的内部网，排除端口、已缓冲根节点、时钟树与新生成的网络。它在独立工程中加反相器对，重新综合、布局布线、生成 GDS 并计算同一套多工况 STA。预算为 1–512 根网。没有适合的目标时返回 `NO_ELIGIBLE_NETS`。只要任一超限总数上升、负裕量变差或违反时序的端点数增加，候选就不能通过筛选。查看 `feedback.json`，`IMPROVED` 只说明局部比较有所改善。原始数据库保持只读，工艺复验通过独立的 `rtl-flow` 执行。

当最短路径起点是数据输入时，可用 `siliconforge db tune-hold DB NEW_DIR 4` 尝试修复。最后的数字是最多修改的输入端口数，范围 1–64。Agent 选择各工况保持违例最严重的端口，同一端口取最差裕量。它跳过时钟、复位、寄存器起点和已有 16 对反相器的输入，每次仅为选中的数据端口增设一对反相器。没有合适的端口时返回 `NO_ELIGIBLE_PORTS`。

保持修复在独立目录重做布局布线和 STA，写出 `feedback.json`。只有整体最差保持裕量或违例数得到改善，各工况的建立与保持违例数、负裕量、查表截断及转换和电容超限都未回退，才报告 `IMPROVED`。检查范围是填充前的时序估算。报告保留了被退回的候选和无法完成的布线，原版始终保留，修改后仍需重新运行物理检查。

新工程可设置 `signal_fanout`、`repeater_master`、`source_repeaters` 和 `repeat_nets`。主单元必须有受支持的物理引脚及工况表。物理模板中的 `panel_rows` 和 `panel_heights` 见[分区布线说明](../crates/sf-physical/PANELS.md)。时钟树由等深分支构成，不保证布线后的实际时钟延迟相等。

`allow_verified_clock_repair` 对多级缓冲方案逐个反向还原门和端子，校验插树前的完整映射网表 SHA-256，并要求独立检查器确认每轮 CDL 绑定和相同输入下的功能重放。此项检查验证了缓冲改动，无法证明 RTL 本身满足未指定的系统需求。

## 运行公开工程

在发行包启动 SiliconForge，打开 **Backend → RTL flow**。选择 **32-bit ALU**、**Register file** 或 **Sync FIFO**，指定输出目录后编译。进入 **Design DB**，展开 **Timing by corner**，点击 Setup 或 Hold 查看路径，点击相应的 pin 定位。点击 `clock:0` 可以查看第一个时钟分组。这里使用公开合成单元，未发起商业物理验证。

```sh
python -B scripts/verify_digital.py --out run-digital
siliconforge db status run-digital/fifo/run/db
siliconforge db query run-digital/fifo/run/db clock:0
siliconforge db query run-digital/regfile/run/db timing:hold
siliconforge db query run-digital/alu32/run/db timing:setup
```

在源码目录先执行 `cargo build -p sf-cli`。上例要求输出目录不存在。公开回归脚本按实际生成的端口和 GDS 建立三套工程，检查时钟接入、关键路径、SPEF 摘要和跨工况最差裕量。公开的三个合成角用于离线验证接口。真实 PDK、工艺表和验证工作目录单独保管。

| 工程 | 功能 | 接口约定 |
|---|---|---|
| [alu32](../examples/rtl/alu32.v) | 32 位无符号加、减、与、异或 | 只保留低 32 位。使用虚拟时钟约束输入到输出 |
| [regfile](../examples/rtl/regfile.v) | 四个 4 位寄存器，一个写端口和一个读端口 | 上升沿写，组合读，同步高有效复位 |
| [fifo](../examples/rtl/fifo.v) | 深度 4、数据 4 位，带读写指针和回绕位 | 先判断边沿前的状态，满时阻止写入，空时阻止读出，空时数据为零 |

## 分阶段的数据约定

| 修订 | 模块 | 新增内容 |
|---|---|---|
| r0 | 输入固定 | Verilog、门映射、几何模板、GDS 主单元、SDC、三工况 NLDM 与 RC 参数 |
| r1 | 映射与时钟树 | 映射门和标量网络，保留插入缓冲前的网表摘要。时钟分支由两级 INV 组成，可在指定数据端口插入偶数反相器 |
| r2 | 全局放置与行合法化 | 连接关系排序、引脚半周长估算和同类门位置优化，按站点插入端帽、Tap 和 Filler |
| r3 | 通道规划和实际布线 | 规划离散轨道，在横向范围不相交时复用轨道，保存拥塞分布，再落实垂直接入、通孔、供电和体偏置 |
| r4 | 分层 GDS 导出 | 绑定 `mapped.v`、`layout.gds`、工艺参数、输入和版图报告，保持 r3 物理对象一致 |
| r5 | 提取与时序 | 从实际布线状态提取信号与时钟 RC 树，写出 `routing.spef`、`timing.json`。保存每角结果以及分别最差的 setup 和 hold 路径 |
| r6 | 宿主验证 | 保存实际送检 GDS、器件级 CDL、填充差分及 DRC、LVS、ERC 报告。Calibre 在操作者授权的外部环境执行 |

时钟树拓扑在映射后确定，放置时与逻辑门共同优化。时钟偏斜在布线后按实际连接计算。当前布局依据标准单元模板，多条横向通道共用预留纵向接入列。适用范围为同一高度的标准单元行和预定义金属层资源，未覆盖宏块绕障或任意工艺的多层迷宫路由。

## Agent 接入和修复

`siliconforge.rtl-project.v1` 继续兼容旧工程。项目可设置 `cts_fanout` 和 `hold_pairs`，后者为数据输入端口到反相器对数的映射。工艺模板可选 `global_route`、`refine_placement`、`channel_margin`、`channel_limit`、`local_ports` 和 `center_ports`。多工况输入使用 `siliconforge.sta-corners.v1`，各角应使用一致的引脚和 RC 网络，细节见 [sf-sta](../crates/sf-sta/README.md)。

宿主经 [rtl-flow](rtl.md) 选择固定候选，MCP 分阶段交接。初次物理检查后，只有已登记的 DRC 类型和时序条件可触发修复。对于时钟及保持时间修改，`allow_verified_clock_repair` 需要独立适配器提供网表、CDL 和功能证明，还必须固定原始逻辑、工艺映射、供电、时序库和约束。不可将流程的时序通过状态视为签核或自动豁免。

## 取舍

一个源文件允许多个模块定义、单一顶层、整网等宽具名连接和共用同步清零时钟域。综合最多 128 个模块定义、32 层、2,048 个展开节点、4,096 个状态位、32,768 个门，实际布通规模还受工艺模板、轨道、文件预算和内存约束。大设计的功能重放不穷举所有状态。尚不支持 RAM 推断、异步跨时钟域、片上变化及填充后寄生提取。线电容使用工艺单位长度近似，三套时序角共用同一组标称 RC 参数。

## English

The bundled ALU, register file and synchronous FIFO use synthetic fixtures. Start **Backend → RTL flow** or run the commands above in a fresh directory. The database links the mapped circuit to cell locations, routed wires, clock banks, extracted SPEF, timing paths and physical evidence. Each MCP grant advances one stage. A trusted local host may run licensed checks and import their outputs. The implementation supports a bounded unsigned Verilog subset and row-based channel routing. Its timing model uses a single nominal RC network across characterized cell corners. It does not certify production readiness.
