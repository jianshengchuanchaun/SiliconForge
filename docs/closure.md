# 验证管理器与自动修复 · Verification and timing closure

## 从工作台开始

1. 选择一个已有检查记录的数字工程，进入 **验证管理器**。核对工程、任务编号、物理检查结果和 STA。原片、候选和正在执行的作业分别记录。回执到达后仍需检查报告。只有日志时，不产生通过结论。
2. 打开 **自动修复与时序收敛**，选择一个输出父目录。**核对验证报告** 会重新读取本轮数据库、GDS、CDL、原始报告和规则执行证据。**时序候选搜索** 只运行本地实现与填充前 STA，可先用两个候选试跑。搜索会为每个方案重新布局、布线并评估多个工况。没有匹配方案时保留原版。
3. 如果 DRC、LVS 和 ERC 均已通过且仍有时序问题，选择确认过的本地 Python 适配器，勾选本次授权，点击 **时序优化并复验**。程序先搜索并独立重编译，再核对网表、GDS、SPEF 和工况指标。通过预检后才执行适配器。候选若仍有违规，可以作为下一轮输入，不能据此签核。
4. 已有物理违规时，先加载[修复计划](counter.md)，选择 **按修复计划复验**。基准工程和填充状态必须唯一匹配。所有活动 DRC 规则需在 `allowed` 内，`when` 的每个触发条件都必须成立。LVS 或 ERC 失败还要指定对应的 `LVS_FAILURE` 或 `ERC_FAILURE`，以 `require_result_sha256` 绑定本轮结果，`allowed_erc` 覆盖所有活动 ERC 规则。没有对应方案时先由工程师检查连接、供电或工艺配置。
5. **对比两轮验证** 要求新的物理任务在基准检查结束后启动。存在新违规、违规恶化、检查范围变化、证据缺失或逻辑不符时，不能自动替换原工程。正裕量缩小但仍满足约束，不记为新增时序违规。结果与人工复核分开记录。自动执行不使用豁免，也不允许发布。

## v0.20 保持修复与长网分支

`siliconforge db tune-hold DB OUTPUT 6` 从当前布线版中选取最多六处保持违例。除数据输入端口外，支持 `pin:实例名/数据脚` 形式的寄存器终点。程序只在指定支路串接偶数级反相器，同时检查其余负载、原信号源和极性。新增缓冲链可能改变生成实例的序号。已有驱动调整时，程序按端口或数据脚和链内位置匹配原调整记录，遇到信号树改组等无法确认的情况就停止复用。

分区布局会重新估计各区需要的布线轨道，最多迭代四次，然后在副本上完整布线、复算多工况时序。原工程保留。若出现电气退化或保持没有改善，候选不会获选。查看 `feedback.json` 中的 `status`、`panel_fit` 和 `candidate`。估计结果不能复用原版的物理检查回执。

启用 `weighted_regions` 后，可以在 `region_nets` 中只列出需要跨区调整的网。该列表不允许重复，每个名称都要在 `net_weights` 或 `sink_weights` 中配置。省略列表或留空时，全部权重参与分区。水平位置调整仍使用完整权重表。

需要拆分内部数据网时，可在 `electrical_eco` 中同时指定 `"split": {"data": 4}` 和 `"split_driver": {"data": "INV_X2"}`。后者选择每对新反相器的前一级驱动单元，必须属于已声明的 INV 等效族，强度至少等于基础单元。未指定时沿用原设置。禁止借用其他逻辑类型、时钟网或未拆分的网名。

The hold probe preserves prior drive choices by endpoint and stage, refits panel heights, and evaluates the routed copy. The optional `split_driver` map selects a characterized first-stage inverter for each listed split net. Every revised layout needs its own physical and timing checks.

## v0.18 驱动优化与填充后复查

运行 **时序候选搜索** 时，已定义 `drive_cells` 和 `drive_outputs` 的工艺可以使用门尺寸调整和数据分支缓冲。驱动表按逻辑类型列出等效单元及驱动档位，输出表声明物理输出引脚。必须先由库维护者核实逻辑、端口、版图、CDL 和各工况 Liberty 的对应关系。调整计划绑定原映射网表的 SHA-256，保留原时钟树。分支采用成对反相器。区域布局参数 `region_sweeps` 与 `stretch_weight` 默认关闭。搜索结果仍按每个工况的实际布线后 STA 筛选。

对已填充且有物理检查回执的 r6 工程，可在 **自动修复与时序收敛** 选择 **填充后提取与 STA**。输出使用 `db` 旁边的新目录 `postfill`，不会改写 r5、r6 或覆盖已有目录。重新载入工程后，在时序页面核对两次分析的工况、负载、转换时间、查表边界与关键路径。

```text
siliconforge db postfill trial/db trial/postfill
siliconforge db tune-postfill trial/db proposals 2
```

命令核对实际受检 GDS、填充差异、综合与布线状态、SPEF、SDC、库和物理回执。输出含 `extraction.json`、`postfill.spef`、`timing.json` 和 `manifest.json`。有时序和填充记录的自动复验会对新副本执行此步骤。缺少有效结果、存在违规或查表越界时，原版继续作为基准。核对或比较含填充的受检工程时，程序在临时目录重新提取，再将结果与填充前记录分别显示。

该模型依据已配置金属层的同层边缘和相邻层投影，估算填充带来的附加电容。它保留原布线电阻和约束，未求解完整浮置耦合网络。通过该检查仍需人工复核和工艺认可的提取及签核。

选择 **按填充后时序搜索** 时，程序从已封存的受检 GDS 重新提取。直接驱动出现慢引脚时，可按同一驱动单元的相近负载筛选需要缓冲的内部网。程序保留已有缓冲树，重新估算各分区行高。已有 `electrical_eco` 计划时，程序将违规接收端追溯到驱动实例，在同一计划内选用更强的等效单元，并为部分多负载网络调整布局权重。回放时核对原始映射、实例引脚和时钟树。候选预算至少为 2 时，还可从受检版图逐层计算单位线长的填充附加电容，按候选的实际走线预估风险，选择下一轮需要增强的驱动。第二轮占用一个候选名额。敏感性分析只用于筛选，不能代替重新填充后的提取。候选即使填充前通过，也只标为 `IMPROVED`，还需重新填充并复验。若填充前 STA 已通过，`feedback auto` 可自动转入此路径。没有符合条件的方案时保留原版。

配置中 `clock_weight` 控制时钟支路的布局权重，`net_weights` 可按网络指定权重。每个键必须对应唯一驱动，值为 1 至 32 的正整数。使用非空权重表需启用时序布局迭代。`drive_cells` 的同族单元和输出引脚须提前核对，布局权重不会修改时序库或电气限制。

### 金属短线面积修复

已知错误来自信号引脚到布线主干之间的竖向金属时，在工艺副本设置 `escape_min_area_dbu2`。取工艺最小面积（µm²）乘以每微米数据库单位数的平方，向上取整。该字段只作用于竖向引出线，不改变检查规则。未指定或设为 0 时保留原有布线行为。

当线段面积不足，路由器按布线网格等量外扩两端，保留过孔位置。无法满足芯片边界和相邻导线间距时停止。修复流程允许提高面积下限，禁止降低已有下限。把工艺副本和新摘要写入限定具体错误规则的候选计划，在 **自动修复与时序收敛** 中按计划重新实现、填充和复验。遇到其他未覆盖的规则，应先检查对应标记。

## 运行状态

`--studio-watch DIR` 添加本地扫描目录，可多次指定。远程检查需要已配置的 SSH 主机、密钥和检查环境。示例中的主机与编号均为占位符。

```text
siliconforge-viewer --studio-module verify --eda-host engineer@eda-host --studio-track chip:sf-example
siliconforge-viewer --studio-module closure --studio-theme light
```

打开 **指定监控任务** 可录入 `chip:sf-编号` 或 `block:sf-编号`，最多 16 项。用 **只读刷新** 采集日志年龄、上一条操作、进程用时、CPU 和内存。可以在该页面选择周期采样。采样不会启动、终止或重提检查。日志长时间未更新只说明没有观察到新记录。操作条数不等于已完成工作量，不能据此精确估计剩余时间。

## Command line

Run in an unpacked distribution with the matching CLI, Python 3 and scripts. A trial is the directory **containing** `db/`, `build/` and the original verification bundle. The timing command takes the database itself. Use an unused output path for each action.

```text
siliconforge feedback inspect run/trial-1 inspection.json
siliconforge db tune-timing run/trial-1/db search-output 2
siliconforge feedback compare run/trial-1 retry/trial-0 comparison.json
siliconforge feedback auto run/trial-1 new-run 2 adapter.py SHA256 --authorize-verify
siliconforge feedback repair run/trial-0 plan.json new-repair adapter.py SHA256 --authorize-verify
```

- A search accepts a budget from 1 to 8. It is intended for supported sequential, partitioned designs. Candidate parameters include clock and signal fanout, source repeaters, row partitions and ordering. The timing library, RTL, constraints and process rules stay fixed. The search uses estimated RC on routed metal before fill.
- For a verified filled block, run `db postfill` to obtain estimated post-fill SPEF and corner timing. Use `db tune-postfill` to rebuild proposed changes from the sealed design. The search recomputes the baseline from checked geometry. For an existing electrical ECO, the agent can strengthen equivalent drivers while retaining the branch topology. With at least two candidate slots, a layer-by-layer estimate of added capacitance per wire length can flag further drivers after rerouting. A refinement consumes a candidate slot. A successful screening result still needs a new fill, DRC, LVS, ERC and post-fill analysis.
- For a minimum-area error on a vertical escape wire, configure `escape_min_area_dbu2` in a copy of the routing technology. The router extends both ends on grid while keeping vias fixed. The feedback flow rejects any decrease in the configured area floor. A rule-specific repair still requires new fill and physical verification.
- Physical retries use a trusted operator-supplied Python module implementing `verify(trial, step, build)`. It returns the source CDL, checked GDS and local result path. The module can execute code with your permissions and connect to its configured host. Inspect the adapter and its dependencies before approving it. A digest checks the chosen bytes only. The application never takes executable paths from model responses or rule reports.
- An authorized attempt writes to a new directory. The local agent compares evidence across the same process, logic, rules, verification tools and timing scope. The ordinary Studio flow still stops at local implementation. Verification requires an appropriate licensed checker, process files and source netlist. A layout alone cannot establish logical equivalence or generate an RTL baseline.
- `CLOSED` describes a pre-fill timing search. For a filled block with STA, `CHECKS_PASSED` requires passing the post-fill estimate and the executed physical checks. Adding fill requires a fresh estimate for the candidate. Removing fill from a checked block prevents automatic promotion. Production release still requires a qualified extraction, complete verification and human approval.
