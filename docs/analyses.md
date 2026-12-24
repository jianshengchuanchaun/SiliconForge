# 本地分析与 Agent 修复

在 **验证管理器 → 本地分析** 中选一份工程数据库。形式证明和静态电源分析需要 r4 的布线 GDS 及映射网表。外部提取需要 r6 的受检版图、源网表和通过的 LVS。工具默认读取数据库同级的 `formal`、`power`、`pex` 子目录。清单绑定工程摘要，旧工程的检查状态独立保留。所有结果均禁止自动放行。

## 操作

以下命令在发行包根目录执行。每个输出目录必须是新目录。命令行的 `DB` 指含 `r0/manifest.json` 的本地目录。源码环境可以从仓库运行对应 Python 脚本，或使用包含配套脚本的完整发行目录。公开示例不含工艺库、器件模型、客户验证材料或第三方 EDA 程序。

```text
siliconforge db formal DB examples/rv32i/state-map.json formal
siliconforge db power DB dc.json power
siliconforge db pex DB receipt.json pex
siliconforge db pex-routed DB receipt.json pex-routed
siliconforge db postfill DB postfill
siliconforge db hold-eco DB hold-policy.json hold-next
siliconforge db power-eco DB pdn-policy.json pdn-next
siliconforge db access-eco DB access-policy.json access-next
```

- **形式等价**需要 Python 3.11+，Yosys 或 yowasp-yosys、z3-solver，建议安装支持 CaDiCaL 1.9.5 的 python-sat。发行目录下 `tools/formal` 可用作隔离安装位置。使用匹配当前 Python 平台的软件包，例如 `python -m pip install --target tools/formal yowasp-yosys z3-solver python-sat`。预先检查第三方包和可信工具路径。外部流程独立展开 r0 首层文件和 r4 映射网表，依据库中声明的 INV、AND2、XOR2 和正沿 DFF 建模。令原始输入和状态可取任意二值，比较全部输出和下一状态。任一位不同即可构成反例。只有 UNSAT 才记作等价。状态映射由工程师指定，需检查位序和时钟极性。未覆盖 X/Z、模拟行为、器件延时或 ISA 全空间正确性。旧核用 `examples/rv32i/rvmini-state-map.json`。[独立 ISA 回放](../examples/rv32i/README.md)另行验证。
- **IR 和 EM** 使用两张直流电阻网络和逐实例电流。先复核供电点、片阻、过孔电阻、开关活动率、温度及电流限额。门限取自绑定的情景。更换供电位置会显著改变结论。[模型与合成例](power.md)
- **外部寄生**从指定文件重新清点互连 R、接地 C 和耦合 C。网络电阻之和只用于核对元件，不能代替端到端等效电阻。耦合电容总量只计一次。无有效 RC、原件变化、错版网表、顶层不符或日志缺失均不接受。导入回执需来自可信操作环境，摘要只验证内容一致性。当前输出 `net-rc.json` 与 `manifest.json` 保留 `sta_backannotated=false`。布线及填充后的多工况时序仍使用[内部几何 RC 模型](closure.md)。在建立逐引脚映射、耦合策略和寄生去重基准前，不能将两者混用。

## 外部提取操作员

在已配置许可与工艺环境的主机运行 `python -I -B scripts/sf_signoff/xact.py DB PLAN.json NEW_DIR PLAN_SHA256 --authorize-extract`。它在独立目录内依次执行 Calibre LVS 与 xACT RCC。仅使用已审查的工艺入口，TVF 可以执行程序。常规 MCP 分析只导入结果，不会执行提取命令。

计划使用 `siliconforge.xact-plan.v1`。要求 `release_allowed=false`，`binding` 取自 `pex.verified(DB)`，`calibre` 和 `calibre_sha256` 固定可执行文件。计划同级的 `deck` 与 `deck_sha256` 指定模板实例。模板读取工作目录的 `input.gds` 和 `source.cdl`，写出 `lvs.report` 与指定的 `netlist`。用 `assets` 将绝对工艺路径映射至 SHA-256。其余字段是 `environment`、`cpus`、`corner`、`format` 和 `device_layout_effects`。仅支持解析器可核对的平坦 DSPF、SPEF 或 SPICE 子集。若工艺要求单独的提取参考或特殊网络模式，应由工艺操作员保留来源和差异，并独立验证提取 LVS。

`siliconforge.pex-run.v1` 回执记录 binding、引擎、工况、格式、规则及技术文件摘要、退出码、LVS 结果、日志和网表文件名与摘要。xACT 还需两阶段退出记录、两个日志和 LVS 原件。发现提取尚未结束或无法解析时，保留现场，勿录入成功结论。

### 门级提取与参考网表

默认 `extraction_level="flat"`，可省略该字段。要按标准单元边界提取互连，在受信任计划中指定 `extraction_level="gate"`、`hcell_file` 和 `hcell_sha256`。映射文件与计划同目录，摘要使用原文件字节的 SHA-256。每行按顺序写版图单元名和源网表单元名，以空格或制表符分隔。下列名称为合成示例。

```text
INV_LAYOUT INV
DRV DRV
```

映射须一一对应，排除顶层。第二列必须出现在原始 `source.cdl` 的 `.SUBCKT` 声明中。当前支持简单 ASCII 名称，每行两列，无空行或注释。适配器把映射复制为工作目录的 `cells.txt`，在两个阶段前后复核文件摘要。以两个工作线程为例，回执的 `steps` 按以下顺序记录 `stage` 和逐项拆分的 `args`，不包含可执行文件与末尾的规则文件。

```text
lvs   -lvs -hier -turbo 2 -hcell cells.txt -spice svdb/design.sp
xact  -xact -xcell cells.txt -rcc -corner all
```

若工艺要求恢复空子电路声明，计划同目录提供 `library.cdl`，并填写 `extraction_reference_sha256` 和 `reference_change`。模板必须指向这份提取参考。原始 r6 `source.cdl` 及其摘要保持不变。提取参考只允许在原文件之外层新增一个未重名的 `.SUBCKT` 声明、一行可选的 `*.PININFO` 与 `.ENDS`，引脚顺序须一致。其余字节必须与原件完全相同。出现器件、额外指令、修改原有连线或嵌套声明均拒收。提取 LVS 必须单独通过。

独立导入时，把 `receipt.json`、`lvs.log`、`xact.log`、`lvs.report` 和网表置于同一目录。两个阶段各提供整数 `exit_code=0` 和 `log_sha256`，顶层提供 `lvs_report_sha256`、`log="xact.log"` 和对应摘要。门级回执还需 `extraction_level="gate"`、`hcell_file="cells.txt"`、`hcell_sha256`、整数 `hcell_count` 及映射原件。使用独立提取参考时一并提交 `library.cdl`、其摘要与差异说明。结果清单保留提取方式、映射信息及参考差异，原件留在回执目录。门级互连统计不覆盖单元内部晶体管级 RC。时序回标状态仍为 `sta_backannotated=false`。

### 填充前的门级信号互连

全量填充提取受到内存限制时，可单独检查同一设计的 r4 布线原版。用 `siliconforge db pex-routed DB receipt.json pex-routed` 导入已完成的提取。直接运行脚本时使用 `python -I -B scripts/sf_signoff/pex.py DB receipt.json pex-routed --routed`。两条命令均只读取本地文件。默认 `db pex` 拒绝 r4 回执，`db pex-routed` 也拒绝 r6 回执。

回执保留由 `pex.verified(DB)` 生成的完整 r6 `binding`，包括填充后 GDS 的 `checked_sha256` 和原始 `source_sha256`。继续提供上文要求的 Calibre xACT 门级映射、两阶段记录、退出码、日志、原始网表与这次布线后提取专用的 `lvs.report`。另需填写以下字段。

| 字段 | 取值与核对方式 |
|---|---|
| `extraction_stage` | 固定为 `r4`。 |
| `extracted_layout_sha256` | 必须等于 `DB/r4/artifacts/layout.gds` 的摘要，且与 r6 记录的原布局摘要以及填充报告 `before` 相同。报告 `after` 必须与实际受检 GDS 一致。 |
| `excluded_nets` | 明列四个不重复的网名，必须与 r0 技术文件中的两条供电网和两条体偏置网完全相符，并且均为源网表顶层引脚。 |

如附带 `inputs`，其中的 `input.gds` 摘要应指向 r4 原版，`source.cdl` 摘要应指向 r6 原件。独立提取参考仍按上文校验。导入器在解析前后复核 r4 附件、r6 绑定与填充报告。禁止复用填充后的 LVS 报告。

清单用 `scope="external_routed_signal_rc_inventory"` 和 `extraction_stage="r4"` 标识填充前的门级信号互连，并保留版图摘要和排除名单。该范围不覆盖填充产生的寄生效应、供电网、体偏置网或单元内部晶体管级 RC。结果保持 `sta_backannotated=false`、`release_allowed=false`。应另行执行填充后提取与时序检查。

### 电阻符号与警告

DSPF 默认要求非负元件数值。实际 xACT 输出可能包含带负号的电阻。操作员显式提供 `audit_signed_resistors=true` 时，仅对 Calibre xACT 的 DSPF 清点这种记录。清单保留原始符号、所在网络、首行和数量，状态为 `REVIEW`。不得把负值取绝对值、截为零或直接交给时序、电源求解器。日志末尾的 xACT 错误计数非零时拒绝导入，出现警告时复核实际工艺覆盖。

## 交给 Agent

```text
siliconforge mcp --design-db DB --allow-analysis KIND INPUT.json SHA256 NEW_DIR
```

主机选择单个 `formal`、`power`、`pex`、`pex-routed`、`hold-eco`、`power-eco` 或 `access-eco`，固定输入摘要与新目录。Agent 调用 `design_status` 读取 head，然后调用 `run_analysis`，唯一参数为 `expected_head`。回执含状态、摘要和关键指标，在主机上保留原始报告。授权只用一次，版本或输入变动时拒绝。合成和布线继续用 `--allow-step`。未授权的会话保持只读。

保持裕量策略可写为 `{"schema":"siliconforge.hold_eco_policy.v1","stage":"auto","target_ps":100,"max_targets":64,"span_um":47,"congestion_effort":1,"sink_weight":4}`。100 ps 是额外的优化目标。原始 SDC 和工艺时序检查保持不变。查看[短路径和拥塞指标](../crates/sf-physical/PANELS.md)。电源策略可写为 `{"schema":"siliconforge.power-eco-plan.v1","power_manifest_sha256":"…","allowed_ring_dbu":[128,160]}`，替换实际清单摘要和工艺允许宽度。

**接入点修复**适用于一类标准单元同名引脚的全部实例均出现相同包围错误、且已有工艺允许的替代接入点的情况。策略 `siliconforge.access-eco.v1` 指定顶层 top、master、pin、原坐标 before 与新坐标 after、expected_sites、规则计数 rules、主包围规则 enclosure_rule、策略同级的原始 ASCII 标记 rdb 和 rdb_sha256。binding 包含 stage=stream、stream_head、layout_sha256、project_sha256、tech_sha256。默认要求 verify_head 为 r6 清单摘要、release_allowed 为 false。工具复读 DRC 原件，核对 N / FS 翻转、数据库单位、实际 V1 和每一处标记，只允许沿第一层金属纵向移位。配置中的坐标需由工艺人员复核。提前筛选可显式使用 screen_only=true，此时只有位置关联，不能判定修复成功。只改变工程副本内的布线接入点，标准单元库保持原样。

独立复验后执行 `python -I -B scripts/sf_signoff/feedback.py compare CLI OLD_TRIAL NEW_TRIAL NEW.json --access-policy POLICY.json`。工具从原始 DRC 回执重新推导修复，要求新工程摘要逐字节匹配，且规则、网表、约束和填充范围不变。两轮任务必须按先后顺序执行。保留原始清单供审计。

修复建议只生成独立工程。对每个新工程重新构建、检查功能与形式等价、重新填充，使用获准的物理验证适配器提交检查，回收 DRC、LVS、ERC 后重新提取并核对 STA、电源。遇到未知规则、失配、未确认的模型或失败的回执时保留原版。独立并行试验只作对照。自动选版仍须满足[复验顺序和防回退规则](closure.md)。