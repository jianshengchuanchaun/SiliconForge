# Calibre · Agent 自动检查与单元修复

## 桌面 PDK 窗口与全片检查

先打开目标 GDS，在顶栏选 **PDK**。点 **Open profile…**，或选择包含 `profile.json` 的目录。检查顶层、工艺、金属栈、映射覆盖和主机。点击 **Layer map…** 可以直接读取 `.layermap` 或 `.map`，也可以在启动时传入 `--pdk path/to/file.layermap`。四列分别为层名、用途、层号和类型。层表模式可独立运行，不依赖 Python。使用厂商工艺目录执行检查时需要准备配置和对应的执行器。程序仅将经校验的层名用于显示，未映射的层仍保留在原始 GDS 中。

```powershell
.\siliconforge-viewer.exe private/chip.gds --pdk private/profile.json --eda-host user@eda
.\siliconforge.exe pdk-check private/profile.json
.\siliconforge.exe signoff private/chip.gds private/profile.json --mode drc --eda-host user@eda
.\siliconforge.exe signoff private/chip.gds private/profile.json --mode both --source private/chip.cdl --eda-host user@eda
.\siliconforge.exe mcp private/chip.gds --signoff-profile private/profile.json --source private/chip.cdl --eda-host user@eda
```

- 只打开界面或检查配置不会提交任务。选择 **Run DRC**、**Run LVS** 或 **Run both** 发起检查。LVS 使用配置中的 `source` 或 **Choose netlist…** 指定的自包含 CDL / SPICE。文件中必须有且仅有一个名称与顶层完全相同的 `.SUBCKT`，不得依赖外部 include、lib 或 HDL。名字匹配后仍需人工确认版本。
- 全片 MCP 固定原始 GDS 和私有配置。无网表时仅开放 `pdk_check` 与 `run_drc` 两项工艺工具。有网表时再开放 `run_lvs` 与 `run_signoff`。支持单一顶层，设计和网表各不超过 512 MiB。修改版图后需要基于新文件明确重建配置。
- 示例配置中的散列占位符均须替换为文件的 64 位十六进制 SHA-256。可选 `source` 相对路径也须加入 `asset_hashes`。不随包分发厂商规则、客户设计、网表或私有执行器。

```json
{
  "schema": "siliconforge.chip.v1",
  "cell": "CHIP", "kit": "PRIVATE", "stack": "PROJECT_STACK",
  "stack_confirmed": false, "release_allowed": false,
  "deck_versions": {"drc": "REV", "lvs": "REV"},
  "deck_hashes": {"drc": "<DRC SHA-256>", "lvs": "<LVS SHA-256>"},
  "layout": "chip.gds", "layermap": "chip.layermap",
  "runner_sha256": "<runner SHA-256>",
  "asset_hashes": {"chip.gds": "<GDS SHA-256>", "chip.layermap": "<map SHA-256>"}
}
```

执行机必须预先配置 SSH 主机密钥、Bash、Python 3 和有许可的 Calibre。工艺和规则留在执行机。受信的私有脚本放在 `~/.local/share/siliconforge/<runner_sha256>/gf22_job.py`，接受 `drc|lvs` 和顶层名。输入为独立目录中的 `input.gds` 和 LVS 所需的 `source.cdl`。脚本应校验工艺和规则，写出 `drc.summary` 或 `lvs.report`、原始日志以及 `job.json`。作业清单须绑定模式、返回码、未改动的输入哈希、顶层、工艺、金属栈、执行器、规则和报告。字段见 [confirm_job](../scripts/sf_signoff/chip.py) 和[离线样例](../scripts/test_sf_chip.py)。

每次运行写入配置旁的 `runs/sf-*/`。PDK 窗口只列出匹配的全片记录。操作计数仅反映日志进度。出现 `stale` 时检查连接和执行机，未取得最终报告时不能认定成功或失败。单项轮询最长 12 小时。请保留启动端，SSH 中断或客户端超时后远端作业和证据可以继续保存在 `~/.local/share/siliconforge/runs/`。单份超过 64 MiB 的文件留在执行机，本地清单保留摘要。单独管理两端的私有资料和存储空间。

**Review** 打开 `result.json` 时核对 GDS 和报告摘要。DRC 依据最终规则表与统计，LVS 依据整体结论和比较单元表。退出码为 0 也可能有违规或不匹配。全片模式不自动改写版图或批准放行。缺少可靠的工艺选项、参考网表或最终证据时不得据此签核。

## 隔离单元运行方式

打开受信的本机工具包。在安装目录执行以下命令。示例中的文件名与主机名需要替换为用户有权使用的本地配置。仅在授权的 EDA 机器上处理工艺与设计资料，整个流程不需要模型密钥。

```powershell
.\siliconforge.exe pdk-check private/profile.json
.\siliconforge.exe signoff private/input.gds private/profile.json --mode both --eda-host user@eda
.\siliconforge.exe mcp private/input.gds --signoff-profile private/profile.json --eda-host user@eda --allow-repair
```

- 桌面与基本 CLI 可独立使用。工艺命令额外需要 Windows 的 `python` 或 Linux 的 `python3`（建议 3.12），以及程序同目录下的 `scripts/sf_signoff`。源码开发使用 debug CLI，分发时用 `python scripts/package.py` 一起打包。
- 不填 `--eda-host` 时在本机运行，要求受信的 Calibre 已配置在 PATH 中并有可用许可证。SSH 模式使用既有密钥和固定的 known_hosts，远端需要 Bash、/usr/bin/python3 和已加载 Calibre 的交互 shell。只选受信的 EDA 主机，规则文件本身属于受信输入。每项检查默认最多 300 秒。客户端应允许一次修复包含三轮双项检查。
- 工艺命令将受检 GDS、参考 CDL、规则和依赖写入授权执行机的独立临时目录。普通结束后清理该目录。MCP 可看到单元名、工艺摘要、规则号、坐标及结果，只允许授权的客户端连接。报告、日志、提取网表和运行目录都按私有设计资料管理。
- MCP 启动时绑定版图、配置指纹和执行主机。工具 `pdk_check`、`run_drc`、`run_lvs`、`run_signoff` 使用空对象。只有显式开启 `--allow-repair` 才能调用 `repair_and_verify`。CLI 的对应模式是 `drc`、`lvs`、`both` 和 `repair`。不接受 Agent 指定的命令、路径、主机或批准结果。
- `review_status` 保留最近一次运行的原始输入结论。修改副本可查 `last_run.recheck`。重启后无历史结果，使用保存的 `result.json` 复核。进程返回零仅说明成功生成响应，调用方要检查 `outcome`、各阶段的状态及人工审查结果。

## 适配器约定

私有 profile 由工艺适配器生成。通用 JSON 结构示意见下。哈希占位符须由受信发布方按实际字节填写。工艺文件和商业标准单元不随程序分发。

```json
{
  "schema": "siliconforge.pdk.v1",
  "cell": "DEMO", "isolated_cell": true, "release_allowed": false,
  "stack": "EXAMPLE", "stack_confirmed": false,
  "deck_versions": {"drc": "example", "lvs": "example"},
  "layout": "ref.gds", "source": "ref.cdl", "layermap": "layers.map",
  "drc_deck": "decks/drc", "lvs_deck": "decks/lvs",
  "repair_layers": [[7, 0]],
  "asset_hashes": {
    "ref.gds": "<sha256>", "ref.cdl": "<sha256>", "layers.map": "<sha256>",
    "decks/drc": "<sha256>", "decks/lvs": "<sha256>"
  }
}
```

所有路径相对 profile 目录。参考 GDS 仅含一个无实例的顶层，CDL 只保留同名单元。层表为四列 Stream map。把所有依赖放在 decks/ 下并逐个加入 asset_hashes。映射检查只判断数值覆盖及歧义，不能替代工艺选项确认。受检版图最大 32 MiB，作业输入合计最大 128 MiB，单份返回报告最大 16 MiB。

| 检查 | 执行目录内的输入 | 要求的输出 |
| --- | --- | --- |
| DRC | input.gds、decks/ | drc.summary、drc.results（ASCII 标记） |
| LVS | input.gds、source.cdl、decks/ | lvs.report、extracted.sp，独立保存可选的 erc.db 和短路报告 |

## 结论与边界

1. 新建 `runs/<run_id>/`，以已加载快照的 GDS 编码执行检查。每轮保存证据 JSON、原始工具报告、文件哈希与版本。工具报错、错误顶层、无法解释或不完整的判定不会记为通过。
2. 修复仅针对相对受信快照多出或缺失的单个、无额外属性、允许层上的金属矩形。将新增标记和原有标记按规则、位置和重数分离。存在新增 DRC 时要求空间命中，只有 LVS 退化时要求参考 LVS 通过且只有唯一几何差异。原版与参考相同、证据不足、单位不符或候选不唯一时停止。
3. Rust 编辑器生成 `candidate.gds`，完整快照须精确恢复参考。仅尝试一次，复跑两项，校验规则集合、版本、坐标网格、参考标记以及 LVS。复杂布线、移动已有图元、修改器件、自动加阱接触、密度补偿、规则豁免和全芯片签核不在此范围。
4. `BASELINE_RESTORED` 表示恢复到仍有 DRC 结果的基线。`CHECKS_CLEAN` 表示本轮两个检查在指定选项下均通过。遇到 `BLOCKED`、`INCONCLUSIVE`、`REJECTED` 时保留证据并停止。目录里存在候选文件并不代表复验通过。ERC 需单独核对。所有模式的 `release_allowed` 均为 false。
5. 桌面端打开候选或同次受检 GDS，选择 **Review → Open run…** 并打开 `result.json`。也可用 `siliconforge-viewer candidate.gds --review-run result.json`。界面核对 GDS 与报告的 SHA-256，支持每份 64 MiB 内的已绑定 UTF-8 报告，单独导入的普通文本上限为 1 MiB。文件匹配只能证明一致性，仍需确认报告来源、工艺与运行条件。

## English quick reference

For a hierarchical design, open **PDK**, load the profile or its folder and select the authorized SSH host. The full-chip example above uses a preinstalled, hash-pinned runner on that host. Only the original GDS and an optional LVS source are transferred. Select **Choose netlist…** or pass `--source` to bind a self-contained reference with one matching top. Without a source, only DRC is available. The PDK window shows operations reported by Calibre and links matching final jobs to **Review**. Keep the client running during checks. Large files above 64 MiB stay on the EDA host. Review the process options and any missing layer mappings before interpreting results. Full-chip repair is disabled.

Bind an isolated cell, a trusted profile and an authorized Calibre host at startup. Use the commands above. Omit `--eda-host` for a local installation. A remote job sends layout, source and decks over SSH. Keep all run artifacts private. The profile and worker paths are selected by the host. The optional tools take empty arguments. Use `run_signoff` for both checks or explicitly enable `repair_and_verify` for a single reversible edit to a new file. The editor must exactly restore the trusted reference. A fresh check compares rule sets, marker locations and LVS against that reference. Inspect `checked`, `baseline` and `recheck` under the profile's runs directory. A restored baseline can still fail DRC. Review ERC independently. No outcome grants release approval.

Offline regression commands use synthetic data only.

```text
python -B -m unittest discover -s scripts -p "test_sf_*.py"
python -B scripts/verify_signoff.py
```
