# 静态电源完整性筛查 · Static DC power screening

## 使用方法

在 Studio 的验证管理器中展开 **本地分析**，选择 **IR / EM** 的直流情景配置 JSON。程序在后台启动同目录 CLI。第一次运行在数据库同级的 `power` 目录保存结果，已有目录时用带时间戳的独立目录。重新打开工作台默认读取同级的 `power/manifest.json`。需要复现实验时，应保存实际输出目录、配置以及原数据库。每份情景绑定自己的布线 GDS 摘要。电气筛查独立于 DRC、LVS、ERC 和 STA。

带源码的环境可执行以下公开合成样例。两个输出目录都要是未占用的新目录。

```text
cargo run --release -p sf-power --example power_demo -- power-demo
siliconforge db power power-demo/db power-demo/model.json power-repeat
```

第一个命令生成单负载合成电路、GDS、示例数据库、配置和报告。第二个命令对同一份数据复算。该例使用 1 mA 负载、每方及每个过孔均 1 Ω，正端和返回端有独立的上下两条路径。正端跌落为 7 + (14 × 6) / 20 = 11.2 mV。地线上升为 7 + (8 × 16) / 24 ≈ 12.3333 mV，负载两端共损失约 23.5333 mV。修改 `current_ua.U` 为 2500 并保存配置副本，可以观察超过 40 mV 门限和支路电流超限的结果。

以下命令生成第二个公开合成样例，包含显式供电点、接触电阻、封装电阻、材料与开关活动。所有参数只用于算例。

```text
cargo run --release -p sf-power --example power_demo -- contact-demo --contacts
siliconforge db power contact-demo/db contact-demo/model.json contact-repeat
```

该例每周期平均上升 0.5 次。用 10,000 fF、0.8 V 和 100 MHz 计算出 400 µA 开关电流。加上 100 µA 漏电和 500 µA 内部电流，负载共 1 mA。每条片上路径在 25 ℃ 为 7 Ω，设温度系数 0.01/℃，75 ℃ 时变为 10.5 Ω。计入正端 3 Ω 和地端 4 Ω 的外部路径，损失应为 13.5 + 14.5 = **28 mV**。

## 输入与层次

接受 `siliconforge.fabric.v1` 实现生成的 r4 或更晚版本。完整复核数据库摘要链、r4 布线文件及版图配对，按层次 GDS 复核实例、方向、行电源轨及其标签、供电环、条、接入金属和过孔。仅支持单供电域内的一对正电源与返回网、两种镜像方向 N / FS、标准单元行连续搭接和规则化电源网。每个接入位置须有同心的上下过孔，竖直金属柱需连接上下两个环形水平段。不推测外部 GDS 电气语义。

配置 `siliconforge.power-profile.v1` 的完整例子可通过上面的样例生成。

| 字段 | 含义 |
| --- | --- |
| `scenario`、`layout_sha256` | 情景名、r4 的 `artifacts/layout.gds` 文件摘要 |
| `positive`、`return_net` | 工艺中两条供电网的实际极性 |
| `nominal_v`、`max_drop_mv` | 理想源电压 V、负载两端最大允许损失 mV |
| `rail_label_datatype` | 标准单元行电源轨同层供电标签的 TEXTTYPE |
| `metal` | 与工艺相同顺序的四个金属层。每层给出 `layer` 数字层对、`width_dbu`、`sheet_ohm`、该实际宽度适用的 `max_dc_ma` |
| `via` | 三种单切孔。每种给出 `layer`、`cut_dbu`、`ohm` 和每孔 `max_dc_ma` |
| `sources_dbu` | 按网名列出的 `[x, y]` 整数 DBU 坐标，理想电源点必须落在本网络上方或下方水平环段中心线上 |
| `current_ua` | 按逻辑实例名列出的非负直流电流 µA，应与所有 active 实例一一对应 |
| `current_source`、`resistance_source`、`limit_source`、`pad_source` | 电流、片阻与孔阻、限值与供电点来源。给出分析温度、工作模式、参考文件摘要、单位及必要假设 |

`max_dc_ma` 是给定几何和工作条件下已经换算好的直流电流上限。应从范围明确且有权使用的规则和材料取得。缺少资料时须说明假设，尤其要说明供电点的实际位置、供电接触及封装阻抗、开关活动率和工况。程序不执行工艺规则文件中的任意代码。

## 带供电路径和活动率的情景

选择 `siliconforge.power-profile.v2` 时，保留上述层、几何、供电、电压和来源字段。去掉 `sources_dbu` 和 `current_ua`，在 `operating_point` 内提供下表数据。程序不读取外部路径，也不根据网名推测 Pad 或 Bump 位置。应将实测数据、设计值或假设明确写到来源字段中。

| 字段 | 约束 |
| --- | --- |
| `contacts` | 按正电源和返回网名各提供 1 至 4096 个接入点。每项提供全局唯一 `id`、金属层对 `layer`、整数 `xy_dbu`。点须落在本网络第三层竖直电源柱或第四层水平环段中心线上。重复点和偏离中心线的坐标会被拒绝。 |
| 各接入点的 `contact_ohm`、`package_ohm`、`max_dc_ma` | 工作温度下的接触、封装直流电阻，以及该串联路径的电流上限。两项电阻均非负且和为正。片上节点和理想源之间逐点串联电阻，求解中按实际阻抗重新分配电流。 |
| `frequency_mhz` 和 `activity` | 提供正频率和每个 active 实例的 `leakage_ua`、`internal_ua`、`load_ff`、`rises_per_cycle`，均为非负数。开关电流 µA 等于负载 fF × 标称电压 V × 频率 MHz × 每周期上升次数 × 0.001。漏电及内部电流应对应此工况，内部电流须剔除已计入负载的输出开关功耗。 |
| `reference_c`、`operating_c`、`dc_limits_c` | 温度单位为 ℃。金属和过孔电阻从参考温度换算到工作温度。所有直流限值应由操作员按几何和寿命给出，限值温度必须等于工作温度。 |
| `materials` | 四种金属和三种过孔分别给出 `layer`、非空名称 `material`、每摄氏度的线性电阻系数 `alpha_per_c` 和适用温区 `valid_min_c`、`valid_max_c`。温区须覆盖参考温度和工作温度，且区间内电阻修正倍数 1 + α × ΔT 必须为正。 |

实际的 Pad、Bump 和封装路径需要先映射到确认过的片上接入位置。模型只解各自独立的直流串联路径，未包含共享封装走线及电感。材料名称用于追溯，软件核对层对应关系、温区和数值，不判断材料数据是否经工艺方批准。活动数据按上升次数计数，直接输入每周期双边翻转次数会高估电流。

## 求解方法和输出

每条导线沿连接点切分，电阻按照片阻乘以长度与宽度之比计算。每个实际切孔独立贡献串联电阻。同心双过孔间接入金属不附加面内距离，按传输电流单独筛查。每个实例的耗流加在正负行轨的单元中心。分别求解正电源和返回网带理想边界的静态电导方程，使用对角预条件共轭梯度求解，复核节点电流残差、总供电电流和能量守恒。断网、重复电源点、未知层、缺少负载、非正电阻、未收敛等均返回错误。

- `manifest.json` 记录最大压降、最差实例、分层电流峰值、直流限值利用率、超限数量、供电点电流、收敛数据和输入文件摘要。
- v2 的 `source_model` 为 `series_contacts`。逐点列出接触与封装损失、功耗和利用率。外部接入超限纳入总 EM 数，同时在各网 `contact_violations` 单列。各网 `dissipation_uw` 已包含 `contact_and_package_uw`。情景摘要列出有效电阻、漏电、内部电流及开关电流。假设片上金属完全导通，每侧的外部串联支路并联后正负两侧相加，再乘总电流，即为最大压降的理论下界 `ideal_die_min_drop_mv`。
- `points.json` 记录每个负载的正端下降、地线上升、受电电压和超限支路两端坐标。接入金属与其切孔各有独立限值，超限数按筛查项统计。
- `profile.json` 留存实际输入。上述文件存放在新目录中，数据库保持不变。
- `ESTIMATED_WITHIN_LIMITS` 表示该情景落在给定限值以内。`ESTIMATED_VIOLATIONS` 表示至少一项超限。两者都保留 `estimated=true` 和 `release_allowed=false`。

提取对象是 r4 的标准单元电源网。这里没有求解动态压降、热反馈、完整片上金属电流拥挤、体偏置、完整封装网络、瞬态峰值、交流或均方根寿命规则。非正的局部受电电压表示当前恒流假设已经超出合理工作区。实际签核仍需核对经过确认的供电和负载、完整层栈、工艺认可的提取和 EMIR 工具，以及人工审批。

## 静态压降超限后的有界修复

`power-eco` 用已批准的宽度集合生成一个新工程。输入是完成 r4 的 RTL 工程数据库和同级 `power/` 中的静态报告。先核对分析情景及其来源，再把原始 `power/manifest.json` 文件的 SHA-256 和经工程师批准的宽度写入 `policy.json`。以下示例的占位符需替换为报告文件的 64 位小写十六进制摘要，线宽单位为 DBU。

```json
{
  "schema": "siliconforge.power-eco-plan.v1",
  "power_manifest_sha256": "<sha256>",
  "allowed_ring_dbu": [48, 64]
}
```

```text
siliconforge db power-eco DB policy.json NEW_DIR
siliconforge mcp --design-db DB --allow-analysis power-eco policy.json POLICY_SHA256 NEW_DIR
python -I -B scripts/sf_signoff/power_eco.py DB policy.json NEW_DIR --power OTHER_POWER_DIR
```

三条命令分别用于 CLI、限定输入的 MCP 服务和指定其他报告目录的源码环境。每次用新的输出目录。MCP 中的 `POLICY_SHA256` 绑定策略文件本身，策略内的摘要绑定原报告。摘要用于核对文件一致性，报告来源和工艺适用性仍需工程师确认。

- 程序核对 r0 至 r4 的版本链、工程输入、布线 GDS、配置和逐实例结果，复算电流总量及超限数量。摘要或供电数据不匹配会报错退出。
- v2 还会复算材料校温、逐实例活动电流、各个供电点压降、损耗、超限及片上压降下界。如果仅接触和封装路径已用尽压降预算，输出 `RECOMMEND_ONLY` 并优先检查供电点。新工程仍需校验坐标、负载、工作温度和线宽模型。
- 仅在出现 IR 超限、局部电压仍为正、且无 EM 超限时，尝试一次增宽。Fabric 的 `ring` 同时控制电源环及竖向电源条。脚本从批准列表选取最宽的可用值，要求大于原宽、最多为原宽两倍、不超过 1,000,000 DBU、按两倍布线网格对齐，且严格小于环间距和两条电源条的偏移差。这个选择为压降留出余量，仍需检查拥塞和实际间距。
- `CANDIDATE` 在 `NEW_DIR/project/project.json` 生成候选。仅改 `tech.ring` 和对应的文件摘要，原样保留 RTL、时序、供电和其他设计参数。基线电流及供电位置保存在 `baseline-profile.json`。若已有 EM 超限、静态压降合格、恒流假设失效或无合适宽度，只输出 `RECOMMEND_ONLY`，不写候选工程。
- 候选始终保留 `candidate_verified=false` 和 `release_allowed=false`。重新生成版图，复核形式等价、填充、DRC、LVS、ERC、寄生参数和多工况时序。新 IR/EM 配置必须关联新版 GDS，按实际宽度核定电阻和电流限值，保持相同的实例电流、供电坐标、电压和压降门限。基线记录不能直接绑定新版版图。若拓扑或负载变化，应另作情景分析。

## English

Run `siliconforge db power DB PROFILE.json NEW_DIR` on a sealed fabric database. The node model checks row rails against hierarchical GDS cells, includes both supplies, and uses ideal source coordinates, constant instance currents and width-specific DC limits supplied by the operator. The synthetic example above generates a complete profile and an analytically solvable fixture. The report is a scenario estimate. It supplies no authorization to release a design.

Use the `--contacts` demo for a v2 profile. It supports exact layer and DBU coordinates on vertical columns or horizontal rings, independent DC series contact and package resistances, per-instance rising activity, and layer-specific linear temperature coefficients with explicit valid ranges. Enter the current limits at the operating temperature. The example loses 28 mV across both paths, including a 7 mV contact and package contribution. Activity, package data and material provenance require operator review. Shared package networks and transient effects remain outside this model.

Use `siliconforge db power-eco DB policy.json NEW_DIR` for one IR-driven width proposal. Pin the original sibling `power/manifest.json` and approve explicit widths in DBU. A candidate changes only the fabric ring and stripe width setting and its project fingerprint. Invalid evidence stops the operation. A clean IR result, failed operating assumption, EM issue or unsuitable width generates advice only. Rebuild and verify every candidate with unchanged loads and source positions, using a width-appropriate model bound to the new stream.
