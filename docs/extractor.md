# Linux 提取容量预检与进程监控

给本机执行的 [xACT 提取计划](analyses.md) 增加 `resource_budget` 对象后，程序在复制输入前、LVS 启动前和提取器启动前分别检查容量，并监控自己启动的独立进程组。旧计划省略该字段时继续使用原来的调用方式，不启用这些检查。工具不会自动修改系统内存、交换空间、cgroup 限额或其他作业。

## 先做只读预检

将以下示例对象保存为 `BUDGET.json`。数值仅用于说明字段和单位，实际预算应根据同类工况、版图规模、提取模式和本机并发任务确定。1 MiB 等于 1,048,576 字节。

```json
{
  "peak_mib": 4096,
  "ram_reserve_mib": 1024,
  "swap_reserve_mib": 0,
  "work_mib": 8192,
  "disk_reserve_mib": 1024,
  "poll_ms": 500,
  "timeout_s": 3600,
  "grace_s": 3
}
```

在预期执行主机运行以下命令，最后一个参数为已经存在的工作目录。命令只输出 JSON，不载入工艺文件、不启动提取器、不写入目录。只有 `PRECHECK_OK` 返回 0。样本不完整、容量不足和无效预算都返回 2。

```sh
python -I -B scripts/sf_signoff/memory.py BUDGET.json EXISTING_DIR
```

| 字段 | 作用 |
|---|---|
| `peak_mib` | 预计阶段峰值，也是该阶段进程组 RSS 合计的停止阈值。 |
| `ram_reserve_mib` | 工作站和其他作业需保留的物理内存。 |
| `swap_reserve_mib` | 需保留的交换空间，允许为 0。交换空间不抵扣物理内存需求。 |
| `work_mib` | 每个阶段启动时要求可额外写入的工作空间。 |
| `disk_reserve_mib` | 执行期间要保留的剩余磁盘空间。 |
| `poll_ms` | 可选。采样间隔 100 至 10,000 毫秒，默认 500，须短于阶段超时。 |
| `timeout_s` | 可选。每阶段最长 1 至 86,400 秒，默认 86,400。 |
| `grace_s` | 可选。停止时发出 TERM 后等待 1 至 30 秒，默认 3。 |

容量字段都必须为整数，除交换空间保留量以外均须为正。预检读取 `/proc/meminfo` 中的 `MemAvailable` 与 `SwapFree`，解析当前进程的 cgroup 成员关系及挂载点，取可见父级中最紧的约束。cgroup v2 检查 `memory.max`、可见的 `memory.high`、`memory.swap.max` 和相应使用量。v1 检查内存限额，存在内存与交换空间的联合限额时还会独立检查二者之和。宿主机可用量和约束后的余量在报告中分列。无法识别挂载、成员关系或必要计数器时停止，不假定容量无限。

## 在已授权的提取计划内启用

把同一对象作为 `resource_budget` 写入 `siliconforge.xact-plan.v1` 计划，复核计划并重新计算摘要。按原提取流程传入数据库、计划、全新目录和受信摘要。预检通过不代表已授权执行。启用监控时，提取子进程的 `TMPDIR` 指向本轮工作目录，工具自行指定的其他磁盘不在检查范围内。

首次检查还会把 GDS、参考网表、模板和附加映射文件的复制空间计入预算。目录内的 `capacity.json` 给出复制前结果，各阶段的 `lvs.resources.json` 和 `xact.resources.json` 记录最新状态、累计采样次数、可用容量最低值、组内可见进程 RSS 合计峰值及退出码。每次采样原子替换上一份快照，避免日志无限增长。诊断不会保存主机名、命令行或工艺路径。原始工具报告与运行目录仍须留在授权环境内。

| 状态 | 处理 |
|---|---|
| `PRECHECK_OK` | 此次读取的可用资源满足启动条件。在监控记录中，此状态只代表已完成预检。 |
| `BUDGET_REFUSED` | 本阶段未启动。查看 RAM、SWAP、MEMSW 或 DISK 原因，处理可用容量或重新评估实际需求。 |
| `INSUFFICIENT_SAMPLE` | 无法取得可信计数器、进程过快退出导致缺少活动采样，或监控发生异常。即使退出码为零也不能继续。 |
| `RUNNING` | 仅表示最后一次采样时作业正在运行。异常掉电或监控器被强制杀死可能留下旧快照。 |
| `MEMORY_WARNING` | 物理内存、交换空间低于保留量，组内 RSS 超过峰值预算，或已完成日志出现支持识别的低内存警告。 |
| `DISK_PRESSURE` | 工作目录所在文件系统剩余空间低于保留量。 |
| `TIMEOUT`、`INTERRUPTED` | 阶段超时或监控被中断。 |
| `FAILED` | 启动失败、工具以非零状态退出或主进程退出后仍有活跃组内工作进程。 |
| `SUCCESS` | 本阶段通过资源监控并以零状态返回。后续仍需核对 LVS 原件、工具日志和寄生网表。 |

监控遇到压力、超时或运行中采样失败时，给本阶段新建的进程组发送 TERM。等待后若仍有工作进程，使用 KILL 收尾。程序保留未回收的直接子进程来确认进程组归属，拒绝外部 PID 输入。如出现 `CLEANUP_UNCONFIRMED`，应由执行机操作员复核现场。子进程主动切换会话、另建进程组或提交远程执行作业时，监控不能覆盖这些外部作业。

监控按间隔取样。组内 RSS 可能重复统计共享页面，短时突增也可能发生在两次采样之间。预检不预留资源，监控不能保证消除内核 OOM。应结合受控调度、足够的容量余量和独立的系统记录判断失败原因。仅凭退出码 255、低内存提示或进程消失无法认定发生了 OOM。即使资源检查全通过也不会自动放行版图。

## 填充后外部提取与多模式多工况检查

准备同一 r6 数据库、已核对的本地程序和[每个 RC 工况的提取回执或执行计划](analyses.md)。矩阵只接受受检 GDS、源网表、独立 LVS 与原件摘要一致的完整 SPEF。布线前后不同版本的清单、已排除电源网的结果和内部生成的回放均不能替代外部提取。每次运行要新建独立目录。

以下命令分别用于导入已完成的提取，以及在有授权的 Linux 主机串行执行各套已审核的计划。仅执行第二条时才允许启动外部提取器，每个 xACT 计划都必须包含上文的资源预算。TVF 和提取器由操作员审核。文件摘要只核对内容完整性。

```sh
python -I -B scripts/sf_signoff/pex_matrix.py EXE DB IMPORT.json NEW_DIR IMPORT_SHA256
python -I -B scripts/sf_signoff/pex_matrix.py EXE DB RUN.json OTHER_DIR RUN_SHA256 --authorize-extract
```

矩阵请求采用以下结构。把 `binding` 替换为 `pex.verified(DB)` 返回的完整对象，把示例摘要替换为各输入 JSON 原始字节的 SHA-256。工况名称应和相应回执的 `corner` 一致。执行时改用 `"action":"xact"`，在 `jobs` 中由相对路径指向各工况的 `siliconforge.xact-plan.v1` 文件。确认整个矩阵后再计算命令行要求的请求文件摘要。

```json
{
  "schema": "siliconforge.pex-matrix-plan.v1",
  "action": "import",
  "binding": {},
  "release_allowed": false,
  "target": {"hold_ps": 100, "setup_ns": 1.8},
  "jobs": [
    {"file": "low/receipt.json", "corner": "low", "sha256": "<digest>"},
    {"file": "typ/receipt.json", "corner": "typ", "sha256": "<digest>"},
    {"file": "high/receipt.json", "corner": "high", "sha256": "<digest>"}
  ]
}
```

每轮把一组 RC 工况映射到 r0 时序库中的全部温压工况，调用 `siliconforge db backannotate-mcmm DB PLAN OUT HOLD_PS SETUP_NS`。通过轮换映射覆盖每个 PVT 与每个 RC 的组合，每个组合运行原始功能约束和时钟周期缩短 50 ps 的压力测试。三组 PVT 和三份独立 RC 对应 18 个场景。时钟压力测试不提供扫描、测试向量或其他功能模式的覆盖。当前求解器只接受[支持的 SPEF 子集](../crates/sf-sta/README.md)。单文件上限 128 MiB，每组按 PVT 累计上限 512 MiB。

根目录的 `manifest.json` 记录最差 Hold 与 Setup 场景、全部场景、审核项和输入摘要。`rc-N/pex/manifest.json` 是独立提取清单，`analysis-N/mcmm.json` 是本轮的模式和温压报告，`analysis-N/timing.json` 保存功能工况明细。重复 RC 网络、未确认工艺栈或待核对的警告会触发 `INCONCLUSIVE`。提取中断、负电阻审计、镜像冲突、原件改变或网络覆盖不全均会阻止生成完整矩阵。请查看已保留的本地阶段文件。工具不以内部估算补齐缺失场景。即使所有裕量达标，结果也保持 `signoff=false` 与 `release_allowed=false`。

## 合成回归

```sh
python -B -m unittest discover -s scripts -p "test_sf_memory.py"
python -B -m unittest discover -s scripts -p "test_sf_parasitics.py"
python -B -m unittest discover -s scripts -p "test_sf_pex_matrix.py"
cargo test -p sf-agent backannotation
```

测试使用合成内存和 cgroup 文件、模拟提取器与短时 Python 子进程。Linux 额外测试受控进程组的中止，不需要实际 EDA 工具或商业工艺。
