# SPEF 回标与复核

`sf_sta::analyze_spef` 按每个时序角导入一份完整的信号网 SPEF，重新计算驱动负载、各接收端连线延时、时钟、数据转换时间、建立和保持裕量。该接口只读取调用者提供的数据。原始物理检查和几何估算记录保持独立。

## 运行公开测试

在源码工作区运行下列命令。测试使用[手算示例](../crates/sf-sta/tests/analysis.rs)和[合成查找表](../examples/sta/demo.json)，不依赖真实工艺文件。

```sh
cargo test -p sf-sta --test analysis spef_
```

示例的时钟支路有两个串联电阻，阻值依次为 10 Ω 和 20 Ω。两个节点的对地电容为 1 fF 和 2 fF，时钟接收引脚负载为 0.5 fF。接收端的 Elmore 延时为 `10 × 3.5 + 20 × 2.5 = 85` Ω·fF，即 0.085 ps。第二个工况将后一个电阻改为 220 Ω，延时变为 0.585 ps。改变版图中的线长不能改变这两次回标得到的延时。

## 从统一工程数据库复算

先为每个时序角准备同一份受检版图的提取记录。外部模式要求完成 r6 验证、LVS 通过、无排除网、提取清单状态为 `EXTRACTED` 并且格式为 SPEF。清单来源见[外部寄生导入](analyses.md)。`db pex` 保留原始清点结果，独立的 `db backannotate` 才重新传播时序。

```sh
siliconforge db backannotate VERIFIED_DB CORNERS.json NEW_DIR
```

下面是一角计划的字段示意。按实际数据库替换占位符，所有摘要均为原文件字节的 SHA-256 小写十六进制值。输入路径相对于计划所在目录。多角库需要逐角列出对应条目。

```json
{
  "schema": "siliconforge.spef-plan.v1",
  "mode": "external",
  "verify_head": "<r6 manifest SHA-256>",
  "checked_sha256": "<checked layout SHA-256>",
  "source_sha256": "<reference netlist SHA-256>",
  "corners": [
    {
      "corner": "<NLDM corner name>",
      "rc_corner": "<extraction corner name>",
      "spef": {"file": "signal.spef", "sha256": "<SPEF SHA-256>"},
      "inventory": {"file": "inventory.json", "sha256": "<PEX manifest SHA-256>"}
    }
  ]
}
```

仅做数值回归时，将 `mode` 设为 `replay` 并删除每角的 `inventory` 和 `rc_corner` 字段。此模式会保留 `LOCAL_REPLAY` 复核原因，不能获得通过判定。外部模式拒绝内部导出的 SPEF。存在复核项时，总报告和各角的 `status` 均显示 `INCONCLUSIVE`，独立的 `timing_status` 仍保留数值计算结果。两种模式都要求使用独立的新输出目录。完成后先读 `manifest.json` 的 `status` 和 `review_reasons`，再到 `timing.json` 检查各角路径。宿主提供 Agent 一次性分析授权时使用 `--allow-analysis backannotate CORNERS.json SHA256 NEW_DIR`。

## Rust 接口

```rust,ignore
let report = sf_sta::analyze_spef(
    &synth,       // serde_json::Value, mapped design
    &build,       // serde_json::Value, routed design
    &library,     // &[u8], siliconforge.sta-corners.v1
    &sdc,         // &str
    &by_corner,   // BTreeMap<String, Vec<u8>>, exact NLDM corner names
)?;
```

工程宿主应在调用前核对受检 GDS、源网表、提取器、规则及提取工况的原始记录。调用后还要核对返回的 SPEF 摘要、原始库、时序约束、逻辑网表和端点数量。文件头的厂商和工具字段只能辅助诊断，无法证明提取来源。

库中 1 至 16 个工况必须都提供同名输入。缺角、重名和多余输入均返回错误。构建与逻辑设计的映射摘要、顶层和活动实例必须匹配。端口、引脚方向、驱动关系和所属信号来自映射网表与当前工况库。输入缺失、异名、重复或拓扑不支持时，整个调用返回错误，不使用线长模型补齐。

## 支持格式

- 每角一份 ASCII 文件，最大 128 MiB，每行不超过 8,192 字节。空行和独立的 `//` 注释行会被跳过。单条记录必须在一行内。
- 头部依次为 `*SPEF`、`*DESIGN`、`*DATE`、`*VENDOR`、`*PROGRAM`、`*VERSION`、`*DESIGN_FLOW`、`*DIVIDER`、`*DELIMITER`、`*BUS_DELIMITER`、`*T_UNIT`、`*C_UNIT`、`*R_UNIT`、`*L_UNIT`。接受版本标识 `IEEE 1481-1998`、`IEEE 1481-2009`、`IEEE 1481-2019` 的下列共同子集。
- 必须声明 `"PIN_CAP NONE"`，可附 `"NAME_SCOPE LOCAL"`。库引脚电容和 SDC 输出负载仅在对应接收端加入一次。时间接受 PS、NS，电容接受 FF、PF，电阻接受 OHM、KOHM。电感单位只作头部校验，不接受电感元件。
- 使用层次分隔符 `/`、节点分隔符 `:`、总线括号 `[ ]`。允许简单标量、层次名和可选的 `*NAME_MAP`，名称须与网表精确对应。允许 `*1:CK` 一类实例别名，内部节点采用 `网名:正整数`。名称上限为 256 个 ASCII 字符，别名上限为 500,000。层次前缀不会自动删除。
- `*PORTS` 必须覆盖全部顶层信号端口。每个网提供 `*D_NET`、`*CONN`、`*CAP`、`*RES` 和 `*END`。端口用 `*P`，实例引脚用 `*I`。允许坐标 `*C` 和实例所属单元 `*D`，提供单元时必须与映射结果相符。
- 只接受单值参数和每网一棵单驱动连通 RC 树。串联电阻必须为正。负电容、重复编号、并联重复电阻、自环、环路、断开节点、跨网电阻和未识别记录均拒绝。每网节点上限为 250,000。电源网与其他非时序网络应由提取计划预先明确范围，不能原样混入。
- 地电容每节点最多一条。网间耦合电容需要两端网络各有一条数值相同的记录，当前上限为 1,000,000 对。每网声明电容应为地电容与本端完整耦合电容之和。核对容差为该网分项和的十万分之一加上每项及总量各 0.0000000001 fF 的舍入余量。

## 解释回执

`sta_backannotated=true` 表示每个时序网和终端都已匹配并参与重算。覆盖数量、原始文件摘要和规范化网络摘要见各工况的 `parasitics`。原始摘要按文件字节计算。网络摘要按节点名称排序，记录等效电容和串联电阻，用于发现修改日期等元数据后仍复用同一网络的情形。两个不同摘要本身不能证明提取工况有效。

| 字段 | 含义 |
|---|---|
| `ground_cap_ff` | 全部地电容 |
| `coupling_cap_ff` | 两端核对后每对只计一次的耦合电容 |
| `unique_cap_ff` | 地电容加去重后的耦合电容 |
| `total_cap_ff` | 时序计算采用的有效线电容，耦合电容按每个受扰端各计一次 |
| `timing_status` | 按裕量、负载、斜率与查表范围计算的时序结果 |
| `status` | 结合工况和模型限制后的工程判断 |
| `review_reasons` | 所有需要复核的原因 |

合成库、来源占位符、内部 SPEF 回读、跨工况复用同一网络和耦合接地近似均会使本轮 `status` 保持 `INCONCLUSIVE`。回标时采用分布式 Elmore 延时和近似斜率展宽，未计算侵扰信号窗口、串扰、片上变化或脉冲宽度。所有结果都带有 `estimated=true` 和 `release_allowed=false`。

## 本机回归

如已有本地试验目录，在本机将 `SF_STA_REPLAY` 指向同时包含 `db` 和 `postfill` 的目录，再运行下列可选测试。该测试核对内部导出文件的摘要、各角最差路径、裕量和端点数量。输入文件及运行产物均应留在本机。

```sh
cargo test --release -p sf-sta --test local replay_postfill_spef -- --ignored --nocapture
```
