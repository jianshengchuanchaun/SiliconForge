# RTL implementation and timing · 数字实现与时序

当前版本也支持[多工况、时钟树和显式同步寄存器](digital.md)。下方计数器示例沿用单角模型。

Open **Backend → RTL flow** in the desktop bundle. Select **32-bit counter** or **8-bit ALU**, choose a writable output folder and compile. Open **Design DB** to follow setup and hold paths to pins, nets and layout objects. The distributed examples use synthetic timing data and cells. Physical checks require a separate, authorized process adapter.

## 在本地运行

发行包中 **Backend → RTL flow** 提供两个带时序的示例。另一个多输出示例可通过 **Project…** 打开 `examples/rtl/select4/project.json`。选择输出文件夹后编译，再从 **Design DB** 查看时序路径和版图。命令行也可以建立可编辑的独立工程。源码构建先运行 `cargo build -p sf-cli`。使用新目录，避免覆盖先前的试验。

```sh
python -B scripts/verify_rtl.py --out rtl-demo
siliconforge db status rtl-demo/counter32/run/db
siliconforge db query rtl-demo/counter32/run/db timing:setup
siliconforge db query rtl-demo/alu8/run/db timing:hold
siliconforge db query rtl-demo/alu8/run/db port:y7 4
siliconforge db changes rtl-demo/alu8/run/db 5
```

更多信息见[公开例子](../examples/rtl/README.md)、[时序库导入和 SDC 子集](../crates/sf-sta/README.md)与[单阶段 MCP 授权](database.md)。旧的 `compile` 面向不带时序输入的单次导出。

## 输入和模块约定

- `siliconforge.rtl-project.v1` 的 `rtl`、`map`、`tech`、`library` 分别指向相对路径下的 Verilog、门映射、实现工艺、主单元 GDS。四项摘要保存在 `sha256`。可选 `timing` 仅含 `library`、`sdc`、`library_sha256`、`sdc_sha256`。这里的 library 是转换后的 NLDM 表。输入均在 r0 固定。更换约束需新建工程快照。
- v0.13 的单模块入口可处理 1 至 32 位正沿同步复位加一计数器，或带有多条连续赋值的无符号组合模块。组合模块支持 wire/logic 中间信号、前向引用及多组输出，最多 128 位标量输入和 64 位标量输出。小规模设计可穷举，超过预算后使用定向和确定性向量。可用等宽的加减、与或异或、取反、相等比较、位选择和条件表达式。加法默认行波进位，映射可选 `arithmetic: "prefix"`。同步计数器可配置 `reset_fanout`。新的层次展开、单时钟同步寄存器和多工况分析入口见[数字流程](digital.md)。不支持任意时序控制、X/Z 和完整 SystemVerilog。
- 布局器按工艺站点、单元尺寸和引脚列安排镜像行、端帽、Tap 与填充单元。布线器在行的上下通道分配轨道、接入引脚、连接电源环、电源条与体偏置。可选 `local_ports` 缩短端口连线，端口标注在块内通道。顶层拼接前仍需评估可达性。当前路由依赖特定工艺的接入模板和轨道容量。
- 每个候选单独保存 r0 输入、r1 综合、r2 布局、r3 布线、r4 分层 GDS、r5 时序及 r6 验证。无时序输入时 r5 直接保存验证。使用 `db status` 的 `stage` 和 `next` 判断下一步。`db modules` 的 `optional_modules` 标出 STA。服务端可按 `siliconforge mcp --design-db DB --allow-step sta sta-agent` 仅授权当次 STA。物理验证由宿主导入。
- `build/result.json` 对应 r4，`build/timing.json` 对应 r5。时序路径对象按顺序引用真实的 pin 与 port。单角示例使用填充前的网表和布线，包含单元引脚电容和按长度估算的线电容，采用理想时钟和受限 SDC。未提取分布 RC，未分析 CTS 偏斜、串扰及 OCV。正裕量仍需核对查表、电容与转换速率是否有越界。ALU 采用虚拟时钟，约束的是输入到输出路径。

## 自动复验

操作者提供受信任的本地适配器及独立核对的 SHA-256。不要使用来源未知的程序。验证主机、许可、工艺文件与电压假设由本地环境管理。

```sh
siliconforge rtl-flow PLAN.json NEW_DIR --adapter TRUSTED.py SHA256
```

沿用 `counter-flow` 别名和 v1 历史格式。每轮从固定工程重新执行独立 MCP 阶段，并核验 GDS、CDL、规则清单和报告摘要。只有规则全部属于候选允许集合、触发条件命中且 LVS 匹配，才能选择下一个候选。`STA_FAILURE` 匹配 FAIL 或 INCONCLUSIVE。默认锁定映射网表。显式配置 `allow_verified_reset_distribution` 时，仅接受同一计数器的复位扇出选项变化，要求相同的 RTL、接口、单元库和映射规则，并验证每版的二值状态转移。比较候选时须固定约束和时序库。

`history.json` 保存候选、是否采纳及优选轮次。修复通过有限的预设方案完成。遇到陌生规则、LVS 不一致或证据不完整时停止自动修复。每次检查的结论只适用于所列规则、输入和假设。填充后 GDS 与布线版分开保存。所有流程保留人工审阅，不自动豁免或批准流片。
