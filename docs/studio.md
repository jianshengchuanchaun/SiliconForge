# SiliconForge Studio

[简体中文](#工作台) · [English](#workbench)

**Agent 对话**　点击工具栏 Agent 或按 Ctrl+J 显示右栏。左侧 Agent 中心提供完整对话及连接管理。参见[对话和命令](agent-center.md)。

**Agent chat**　Use the Agent toolbar button or Ctrl+J to toggle the dock. Open Agent Center for the full conversation and connection settings. See [supported commands](agent-center.md).

## 工作台

v0.19 在 **验证管理器 → 本地分析** 中显示形式证明、电源情景与外部提取。每一行可选输入文件，也可以读取数据库同级已有清单。旧项目没有对应清单时保持未运行。查看[分析步骤和复验条件](analyses.md)。

完整解压后运行 `siliconforge-viewer.exe` 或 `./siliconforge-viewer`。同目录的 `siliconforge` 负责执行数据库和实现任务。默认先进入工作台。

**v0.23.1**　Ctrl+K 搜索工具与工程，Ctrl+B 收起左侧导航，Ctrl+O 打开工程。中间列表按类型、工程名或说明筛选。右上角“详情”切换工程摘要。详情中的布线和裕量来自历史记录，需在验证管理器核对证据。见[界面规范](../DESIGN.md)。

1. 在中间列表单击工程，再点左侧工具。双击工程或点行尾箭头优先进入设计数据库，其次打开 GDS 画布或 RTL 编辑。**打开工程** 接受工程 JSON 或 GDS，**打开数据库** 选择含 `r0/manifest.json` 的目录。
2. 未配置工艺时，点 **示例工程** 打开发行包中的合成单元流水线 ALU。用 **RTL 编辑** 检查代码。修改行数、布线间距或扇出等已有参数后，用 **另存工程副本** 写入新目录。运行使用磁盘上的工程，请先另存所需草稿。
3. **工程师模式 → 分步运行 → 执行下一阶段** 每次生成一个版本。切换至 **Agent 模式**，可在[连接管理](agent-center.md)设置主控，或输入任务并生成计划。保持任务框为空时，可用快捷预设 **运行全部阶段**，按工程配置执行输入快照、综合、布局、布线、GDS 和时序估算。选择 **本阶段后暂停** 或切回工程师模式，可在阶段边界停止自动推进。关闭程序前请记下输出目录。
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

布图规划与时钟树的设置由实现阶段使用。没有 RTL 或设计数据库的独立 GDS 可直接编辑与检查，不能推断原始 RTL。Agent 依照已确认的阶段和数据库版本执行。外部模型讨论、可信工艺适配器和物理验证各自配置。程序不会因进入 Agent 模式而发送工程数据或启动收费服务。

默认浅色模式采用浅冷灰导航和白色工作区，粉色标出当前工具和工程。最近工程旁的浅绿色徽标显示总数，筛选时保持不变。在工作台或版图编辑器手动切换深浅主题后，下次启动会沿用所选主题。命令行 `--studio-theme light` 或 `--studio-theme dark` 可临时指定。层颜色仍可点图层面板中的色块编辑。

**查看模块详情**　RTL 编辑器中点击模块名即可跳转，长列表通过“跳转模块…”打开。版图侧栏显示全部图层数量，隐藏和筛选图层不改变总数。综合、布局、时钟树和布线页面的数字跟随筛选结果。点击对象行进入设计数据库。

**阅读时序和验证报告**　点击工况行切换路径，再选择 Setup 或 Hold。工况表中保持裕量用 ps，路径时间用 ns。填充对比始终展示各项综合最差值。验证表的浅绿数字统计已列出的检查项，实际状态以各项结论与复核提示为准。

## Workbench

For a verified filled block, open **自动修复与时序收敛** and select **填充后提取与 STA**. Review both stages in **时序分析**. Use **按填充后时序搜索** to look for a repair. Each candidate requires fresh fill, physical checks and post-fill analysis. The report is a geometric estimate and human review remains pending.

Studio starts in light mode and remembers your choice when you switch themes. Press Ctrl+K to find tools and projects, Ctrl+B to toggle navigation and Ctrl+O to open a project. Click a row to select it or double-click to open it. The inspector shows local historical metrics. Check the verification manager for evidence tied to the current artifact.

Click a module name in the RTL editor to navigate to its declaration. The layer badge counts all layers, including hidden layers. Select a timing corner to inspect setup or hold paths. The corner table shows hold slack in ps. Path details use ns. The comparison table keeps the worst values across corners. In verification, a badge counts listed checks regardless of outcome. Read the verdict and review notes for each report.

Start the viewer without arguments. Pick a project title under **最近工程** and choose a tool. **打开** goes directly to the design database or the layout. **示例工程** opens a synthetic pipelined ALU. Use **另存工程副本** to commit drafts to a separate project before running them.

The [Agent Center](agent-center.md) accepts English and Chinese tasks and supports local model decisions.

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
