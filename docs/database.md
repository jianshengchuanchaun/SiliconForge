# 统一设计数据库与 Agent 交接

v0.13 也支持[组合逻辑与带时序的项目](rtl.md)。配置时序后 r5 为 sta，r6 为 verify。下文保留无时序工程的四阶段用法。

## 先试一个公开工程

在可写目录运行以下命令。示例使用合成标准单元，无需商业 PDK、模型或外部服务。源码构建可用 target/debug 下的同名程序。

```sh
siliconforge db modules
siliconforge db build examples/counter/project.json demo-run
siliconforge db status demo-run/db
siliconforge db query demo-run/db net:clk
siliconforge db query demo-run/db inst:u_dff_0 1
siliconforge db query demo-run/db pin:u_dff_0/CK
siliconforge db changes demo-run/db 3
siliconforge-viewer demo-run/build/layout.gds --design-db demo-run/db --design-object net:clk
python -B scripts/verify_db.py
```

桌面从 **Backend → RTL flow** 选择示例与输出位置，编译后进入 **Design DB**。也能直接打开数据库目录。搜索 `net:clk`，点击关联的触发器引脚，再按 **Locate**。只有当前版图与数据库的顶层、DBU 和文件摘要一致时才允许定位。**Copy handoff** 可复制当前版本和接续点。工程路径及库信息只应交给有权访问的本地操作者。

## 阶段接口

| 修订 | 模块 | 消费和产出 |
|---|---|---|
| r0 | init | 将已校验的工程、RTL、技术映射、工艺表、单元 GDS 复制入库 |
| r1 | synth | 解析限定语法，映射门及引脚，检查所有状态转移 |
| r2 | place | 读取映射网表，写入行、实例方向、引脚位置和引出列 |
| r3 | route | 消费放置及引脚，生成信号、电源、过孔和轮廓 |
| r4 | stream | 读取已有连接和几何，生成 GDS、mapped.v 和 3 份 JSON，核对导出前后的对象图 |
| r5 | verify | 由授权宿主导入原始输入、填充前后关系、检查报告、规则与违规坐标 |

`db build` 运行至 r4，输出的 build 目录独立于数据库。r4 对物理检查报告 `NOT_RUN`。平台保留原有 compile、synth 和独立的旧版 MCP 入口。模块级 Calibre 接口和原厂密度填充需要授权环境和本地适配器，见[计数器流程](counter.md)。

修订目录只追加。manifest.json 记录父摘要、阶段、执行方和文件摘要。写入使用临时目录，完成校验后发布到下一编号。并发竞争时只有一个提交成功。未完成的 .tmp- 目录不会被读取，工程可能保留诊断数据。不要手动编辑修订或把个人文件放入数据库。完整性检查可以发现意外修改，无法证明来源身份。重要交接应通过可信渠道核对上一份 head。每个候选工程拥有独立目录，禁止覆盖旧工程。

## 分配给不同 Agent

```sh
siliconforge db init examples/counter/project.json demo-db
siliconforge mcp --design-db demo-db
siliconforge mcp --design-db demo-db --allow-step synth front-agent
```

以上两个 MCP 服务按需分别启动，走标准输入输出。宿主选择目录、模块及执行方标签。默认只暴露 design_status、list_modules、query_object、diff_revision。额外授权后只允许一次 run_module，参数仅有 expected_head，必须等于当前 64 字符版本摘要。该进程没有外部执行、任意路径、报告写入或放行权限。下个进程读取 design_status 后继续，不能跳过阶段。执行方标签用于审计，不提供身份认证。

同一阶段也可以用 `siliconforge db step DB PHASE HEAD ACTOR`。下面的 PowerShell 示例每一步启动新进程。

```powershell
foreach ($phase in @('synth','place','route','stream')) {
    $state = siliconforge db status demo-db | ConvertFrom-Json
    if ($state.next -ne $phase) { throw 'Unexpected stage' }
    siliconforge db step demo-db $phase $state.head "$phase-agent"
    if ($LASTEXITCODE) { throw 'Stage failed' }
}
```

## 物理验证与查询范围

counter-flow 的主控程序为每轮生成 trial-N/db。每轮用四个独立 MCP 服务完成编译，然后交给受信适配器。主控核对真实受检 GDS、独立 CDL、结果与报告数据，重读 DRC summary 和 RDB。宿主内部调用 `db verify DB HEAD RESULT.json SHA256 MARKERS_SHA256`。最后一项固定本轮 markers.json，含重新解析的坐标及结果和报告摘要。适配器、底层规则、主机和审批职责由操作者管理。只有已落库且经过核对的规则集合允许触发后续预设候选。

- 逻辑对象可从综合阶段开始跟踪。物理辅助实例、导线与过孔的 ID 只对相应设计内容有意义。修改几何可能产生新 ID。
- r5 保留 r4 的编译对象图和原始受检版图，填充新增图形只在受检 GDS 中。索引未把这些图形映射为网表对象。
- 验证后可以查询 `violation:1` 或 `rule:规则名`。RDB 与 GDS 的坐标比例按实际单位换算，边界向外取整。与标记框相交的对象只供定位，不能直接确定违规归属。未定位记录只保留数量。
- 仅针对小型、同步复位计数器的受限编译流程。采用目录与 JSON 快照存储，按文件校验和索引读取，保留体积和记录数量限制。暂未覆盖大型芯片的增量数据库、通用 RTL、时钟树、寄生提取和时序收敛。
- 本地工程和数据库可能包含商业库与设计副本。请勿外发。物理检查通过仍需要人工审阅。

## English quick start

The public commands above build a synthetic counter. Each stage consumes the previous committed state. Inspect the object graph, compare revisions and hand off a single next step to another MCP process. The host controls input files, local verification adapters and approval. The offline example stops at stream-out with physical checks unrun. See [RTL flow](rtl.md) for the optional timing stage and combinational example.
