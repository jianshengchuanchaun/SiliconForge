# 数字后端与直接物理验证

## 从门级网表生成 GDS

在解压目录启动 **siliconforge-viewer**，打开 **Backend → Try routed example**，选择输出父目录，按 **Place, route & write GDS**。完成后用 **View routed GDS** 浏览分层版图，用 **View placement** 核对放置方向。每次运行创建新目录。已有工程可用 **Open project…** 或 `siliconforge-viewer --project project.json` 载入。只想看布局时可以切回 **Placement only**。

命令行从解压目录运行。Windows 可在程序名前加 `.\`，Linux 可加 `./`。

```text
siliconforge implement examples/physical/project.json new-run
siliconforge inspect new-run/layout.gds
siliconforge mcp --project examples/physical/project.json another-run
```

公开样例是带引脚和边界的合成库。两级层次含 10 个实例，8 个顶层端口和 30 个单元端子分属 15 条信号网。演示库没有晶体管。几何检查通过时 DRC 和 LVS 仍为 `NOT_RUN`。本地生成这些文件不需要模型、Python 或商业工具。

| 产物 | 用途 |
| --- | --- |
| `placed.def` | 接入位置、放置方向及网络连接的交叉核对 |
| `routed.def` 和 `upper_layers.lef` | 布线交换数据与补充层定义 |
| `physical.json` | 放置、端子、每条网络的金属及过孔矩形，单位为整数 DBU |
| `report.json` | 布局利用率、估算 HPWL、布线长度、过孔数与受支持检查 |
| `layout.gds` | 保留标准单元定义和实例的物理布局，顶层有实际布线和端口 |
| `build.json` | 实际后端、输入、输出及关键中间文件的 SHA-256，几何检查与适用范围 |

## 工程约束

参考 [project.json](../examples/physical/project.json)、[route.json](../examples/physical/route.json) 和 [stream.json](../examples/physical/stream.json)。资产路径相对工程文件所在目录，不能跳出该目录。每个项目应使用对应 PDK 的真实库和工艺参数。

- `netlist` 支持一个已映射的扁平门级 Verilog 模块，采用命名单元引脚。行为级 RTL、综合、时序约束和 CTS 尚未接入。
- `lef` 提供站点、单元尺寸及首层引脚矩形。放置支持 N 和 FS。真实 GDS 单元必须含对应名称、单位、矩形和同名引脚文字。现阶段不支持用任意多边形、复合引脚或隐藏在子层次中的引脚代替该矩形。
- `route` 按次序声明金属和相邻过孔层，提供同一套线宽、净距、孔宽、包围量和搜索步长。可指定正整数 `manufacturing_grid`，默认为 1 DBU。搜索步长、半线宽、半孔宽须与网格相容。修改落点不会移动库引脚。
- `stream` 映射层与类型对，同时锁定 `library_sha256` 和 `route_sha256`。更新经过确认的输入之后重新计算这两份文件的字节摘要。真实单元项目用 `purpose=physical`。合成教学项目用 `purpose=demo`。未提供 `die` 时不会推断或绘制芯片边界。
- `supply_ports` 是可选数组，每项含 `instance` 与 `pin`。仅允许把指定实例中已有的唯一供电文字原名提升到顶层。位置必须位于首层金属矩形或正交多边形内部，经过放置变换后落在制造网格上，并避开信号布线。不会创建供电金属、短接体端或检查完整 PDN。

布线和 GDS 导出分开运行时使用以下命令。导出会重新核对 DEF、布线报告、几何、实际单元引脚及库摘要。现阶段几何检查仅覆盖显式信号矩形、端子和过孔。库内非引脚金属、工艺阻挡、密度、天线、电源完整性、时序和器件提取仍需专门检查。

```text
rtl2gds-backend run --lef examples/physical/tiny.lef --netlist examples/physical/tiny.v --out-dir routed --route examples/physical/route.json --routed-def --grid 17x2
siliconforge stream-out routed examples/physical/tiny-cells.gds examples/physical/route.json examples/physical/stream.json routed/layout.gds
```

## 接入验证和 Agent

用 [PDK 配置](signoff.md) 选择已授权的 Python 3、Calibre、规则集和执行环境。可直接检查后端 GDS，无需先导入 Virtuoso。单元、层次模块及全芯片使用不同范围的配置。

| 范围 | 输入绑定与约束 |
| --- | --- |
| 隔离单元 | 保留原来的单单元约束和显式允许的单矩形修复 |
| 层次模块 | `siliconforge.block.v1`，`scope=hierarchical_block`，`isolated_cell=false`，`repair_layers=[]`，`release_allowed=false`。唯一顶层引用下级，原始 GDS 上限 32 MiB，逐字节绑定。沿用单元适配器的规则入口与资源哈希。参考 CDL 只定义一个顶层，可引用已绑定的空器件声明 `decks/empty.cdl`。禁用任意版图修复 |
| 全芯片 | 通过已安装的专用执行器检查配置固定的 GDS，LVS 需要匹配的参考网表。缺失参考时只启用 DRC |

```text
siliconforge pdk-check private/profile.json
siliconforge signoff build/layout.gds private/profile.json --mode both --eda-host USER@HOST
siliconforge mcp --project project.json new-run --signoff-profile private/profile.json --eda-host USER@HOST
siliconforge mcp --project project.json new-run-2 --pdk-template trusted/profile.json --eda-host USER@HOST
```

项目会话最初公布 `build_status` 和 `run_backend`。后者无参数，只执行预先选定的工程和输出位置。成功后发送工具列表变更通知，Agent 重新获取工具并检查 `build_status`。在已有匹配物理配置时，可调用 `pdk_check` 和 `run_drc`。有匹配参考时可调用 `run_lvs` 或 `run_signoff`，随后读 `review_status`。工程生成成功但工艺配置不匹配时返回 `profile.status=BLOCKED`，无法提交检查。演示工程拒绝加载验证配置。MCP 参数不能更改主机、路径和可执行程序。

全片换版可在 PDK 窗口选择同名顶层的旧配置，点击 **Bind this revision to the PDK…**，或在命令行使用 `siliconforge bind-layout NEW.gds TEMPLATE.json NEW_DIR`。模板须锁定 DRC 规则指纹。新配置使用相同顶层、DBU、层表和执行器，不允许新增未映射或歧义层对，已有缺口显示警告。旧 CDL 不会继承，传入 `--source FILE.cdl` 时还须有 LVS 规则指纹。所有绑定操作均不会启动验证。

## 按真实报告复验

`siliconforge close-loop PLAN.json NEW_RUN_DIR --eda-host USER@HOST` 适用于小型物理模块。省略主机时使用本机 Calibre。只对可信工程和配置运行。每次最多三次 DRC 和三次 LVS，会占用相应许可证。计划格式如下，数值仅为格式示例。

```json
{
  "schema": "siliconforge.closure.v1",
  "project": "project.json",
  "profile": "verified-block/profile.json",
  "profile_sha256": "<SHA-256 of the approved profile>",
  "offgrid_rule": "GRID",
  "grid_dbu": 5,
  "supply_ports": [{"instance":"u0","pin":"VDD"},{"instance":"u0","pin":"VSS"}]
}
```

首次生成的 GDS 必须与已绑定的层次模块逐字节一致。只有指定的网格规则实际命中时才会尝试网格修正。仅当 LVS 明确缺失的同名网络端口集合与授权清单完全相等时，才会尝试提升这些供电标记。每种动作最多一次。程序固定单元库、网表、DEF、参考 CDL 和检查规则，分别保存输入、输出及原始报告。规则计数增加、LVS 从通过变为失败或比较依据不同，均会中止选择新版本。检查报告无法确认时停止流程。最多支持 48 个非零规则的模块摘要。最终 `closure.json` 的 `preferred` 只选择供人审阅的版本，ERC 需要单独复核。

## 比较全芯片结果

在 **Review** 加载当前版 `result.json`，用 **Compare DRC runs…** 选择旧版。当前版默认在右，可交换顺序。点击有当前版标记的规则，画布会定位其几何位置。支持以下入口。

```text
siliconforge compare-drc OLD_RUN NEW_RUN
siliconforge mcp NEW.gds --compare-drc OLD_RUN NEW_RUN
siliconforge-viewer NEW.gds --review-run NEW_RUN/result.json --compare-run OLD_RUN/result.json
```

对照前先核对检查器版本、工艺栈、规则、执行参数和结果摘要。两侧都有受支持的原始结果库时，按规则与规范化整数几何匹配，保留重复数。标记坐标变化可能同时计为消失和新增。仅有摘要时，此类计数留空。MCP 的 `compare_drc` 支持 `prefix` 和 `offset`，每页 20 条规则，合计始终涵盖所有规则。人审导出的候选豁免始终待审，不会扣减原始结果或批准发布。

## 大规模检查的防错与定位

全片配置可增加 `context_layers` 字段，内容为名称到数值层对的字典，例如 `{"DIE":[80,0],"INNER_BOUNDARY":[81,0]}`。检查器会列出在输入 GDS 内没有出现的层对，返回 `REVIEW_MISSING`。名称和层号须来自当前工艺配置。层对出现只说明文件用到了这一层，仍要核对边界尺寸、形状及其所在层次。警告不会修改版图、规则或正式结果。进度记录同时显示最近日志更新时间和结果库大小。

超过 64 MiB 的完整结果库保留在授权的 EDA 主机。可在结果清单已核对后，运行以下命令从原作业读取每条规则的前 32 个标记。需要同一个受信 SSH 主机、Python 3 和 GNU grep。脚本会校验本地证据、远程完整文件哈希及标记数量。

    python -I -B scripts/sf_signoff/sample.py NEW_RUN --eda-host USER@HOST --per-rule 32

重新打开对应 GDS 和运行记录，Review 标注样本范围。抽样只用于定位。完整计数仍来自原始报告。样本不进入精确几何对照，已有 preview 目录不会被覆盖。
