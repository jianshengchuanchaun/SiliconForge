# SiliconForge Studio

[简体中文](#工作台) · [English](#workbench)

## 工作台

v0.19 在 **验证管理器 → 本地分析** 中显示形式证明、电源情景与外部提取。每一行可选输入文件，也可以读取数据库同级已有清单。旧项目没有对应清单时保持未运行。查看[分析步骤和复验条件](analyses.md)。

完整解压后运行 `siliconforge-viewer.exe` 或 `./siliconforge-viewer`。同目录的 `siliconforge` 负责执行数据库和实现任务。默认先进入工作台。

1. 在右侧点击工程名称选中工程，再点左侧工具。右侧 **打开** 会优先进入设计数据库。独立 GDS 会进入版图编辑器。**打开工程** 接受工程 JSON 或 GDS，**打开数据库** 选择含 `r0/manifest.json` 的目录。
2. 未配置工艺时，点 **示例工程** 打开发行包中的合成单元流水线 ALU。用 **RTL 编辑** 检查代码。修改行数、布线间距或扇出等已有参数后，用 **另存工程副本** 写入新目录。运行使用磁盘上的工程，请先另存所需草稿。
3. **工程师模式 → 分步运行 → 执行下一阶段** 每次生成一个版本。切换至 **Agent 模式**，选目标并运行。默认 **运行全部阶段**，按工程配置执行输入快照、综合、布局、布线、GDS 和时序估算。选择 **本阶段后暂停** 或切回工程师模式，可在阶段边界停止自动推进。关闭程序前请记下输出目录。
4. 在进度面板点 **查看本轮数据库**、**打开本轮 GDS** 或 **验证本轮版图**。进入版图后左上角的 **工作台** 可返回。**返回版图** 切回先前的编辑文档及其工程。
5. 在 **验证管理器** 中选择 **加载 PDK / 运行检查**。对应检查需要工艺配置、可用的检查工具及授权。LVS 需要源网表。人工复核页核对报告与版图，并提供 DRC 标记定位。历史报告仅对应原受检文件。本地实现阶段的时序为填充前估算。
6. 已完成填充与模块复验的工程，在 **自动修复与时序收敛** 选择 **填充后提取与 STA**。如已生成报告，直接进入 **时序分析**，核对填充前后裕量和电气超限。若填充后仍超限，选择 **按填充后时序搜索**。返回 `IMPROVED` 的方案仍需重新填充、运行物理检查、提取并复核时序。

| 页面 | 可操作内容 |
| --- | --- |
| RTL 编辑、逻辑综合 | 查阅层次、编辑 RTL 草稿、查询映射与实例 |
| 布图规划、单元布局 | 设置工程支持的行和站点参数，按坐标图筛选逻辑单元 |
| 时钟树、布线 | 检查分支和接收端、调整扇出和通道参数、查找网络 |
| 时序分析 | 切换工况、Setup 和 Hold，查看路径和违规端点 |
| 版图编辑、工艺库 | 查看层次和几何，读入工艺配置或图层映射 |
| 验证管理器、人工复核 | 读入检查记录，按规则定位 DRC，记录下一步决定 |
| 自动修复与时序收敛 | [核对报告、搜索候选、授权复验、比较结果](closure.md) |
| Agent 中心、AI 讨论 | 自动运行本地阶段，或单独配置模型做几何讨论 |

布图规划与时钟树的设置由实现阶段使用。没有 RTL 或设计数据库的独立 GDS 可直接编辑与检查，不能推断原始 RTL。内置 Agent 按阶段和数据库版本执行预设流程。外部模型讨论、可信工艺适配器和物理验证各自配置。程序不会因进入 Agent 模式而发送工程数据或启动收费服务。

工作台的浅色或深色按钮会记忆主题。命令行 `--studio-theme light` 或 `--studio-theme dark` 可临时指定。层颜色仍可点图层面板中的色块编辑。

## Workbench

For a verified filled block, open **自动修复与时序收敛** and select **填充后提取与 STA**. Review both stages in **时序分析**. Use **按填充后时序搜索** to look for a repair. Each candidate requires fresh fill, physical checks and post-fill analysis. The report is a geometric estimate and human review remains pending.

Start the viewer without arguments. Pick a project title under **最近工程** and choose a tool. **打开** goes directly to the design database or the layout. **示例工程** opens a synthetic pipelined ALU. Use **另存工程副本** to commit drafts to a separate project before running them.

**工程师模式** executes one database transition per click. **Agent 模式** runs a bounded sequence with a fresh local MCP grant per stage. It starts with a new snapshot and stops on error or at the requested stage. Floorplan and clock tree settings feed the implementation stages. A timed job adds SPEF and pre-fill STA. Inspect **查看本轮数据库** for results or **验证本轮版图** for the new GDS. The local chain does not schedule physical verification or grant release approval. See [checker setup](signoff.md) and [implementation limits](digital.md).

### Local files and launch options

Studio stores personal history in `SiliconForge/Studio/recent.json` under Windows LocalAppData or the Linux XDG data directory. By default each run gets a new folder under `SiliconForge/Runs`. Select an output location before starting to change it. Use **打开数据库** to inspect retained revisions after restarting.

An optional `projects.json` in the Studio data directory lists locally available designs. Relative paths resolve against that file. A minimal data-only catalog can look like this.

```json
{
  "schema": "siliconforge.studio-projects.v1",
  "projects": [
    {"id": "demo", "title": "Demo", "gds": "examples/array-core.gds"},
    {"id": "alu", "title": "ALU", "project": "examples/rtl/pipe32/project.json"}
  ]
}
```

Save this example alongside an extracted release and run the following commands from that directory. Only explicit inputs such as a positional GDS or `--design-db` bypass the home screen for the legacy editor.

```text
siliconforge-viewer --studio-projects projects.json
siliconforge-viewer --studio-projects projects.json --studio-select alu --studio-module rtl
siliconforge-viewer --studio-agent
```

Supported routes include `rtl`, `synthesis`, `floorplan`, `placement`, `cts`, `routing`, `timing`, `layout`, `verify`, `pdk`, `review`, `flow`, `agent`, `db`, `row`, `netlist`, `rtl-flow` and `assistant`. A catalog contains no commands, credentials or grants. A missing file or stale report requires rechecking. Keep process kits, customer designs and local history outside public packages.
