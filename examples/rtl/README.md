# RTL → GDS 与时序离线示例

三个例子共用 [合成单元库](../counter)、[演示用 NLDM](../sta/demo.json) 和各自的 SDC。需要 Python 3.11 或更新版本，支持发行目录和源码目录。所有产物留在本机。示例不含真实工艺或商业 PDK。

## 建立独立工程

从解压目录运行下列命令。源码目录先运行 `cargo build -p sf-cli`。输出文件夹需要是新路径。

```sh
python -B scripts/verify_rtl.py --out rtl-demo
```

使用 `--cli PATH` 可选择其他版本的 siliconforge 可执行文件。省略 `--out` 时在临时目录中执行全部测试。脚本为每个设计复制其合成库、工艺设置、RTL 和时序文件，生成摘要固定的 `project.json`，再由 `db build` 依次执行综合、布局、布线、导出及静态时序分析。

| 顶层 | 逻辑 | 公开样例的验收范围 |
| --- | --- | --- |
| [counter32](counter32.v) | 32 位加一，时钟上升沿同步高有效复位 | 127 个逻辑单元，248 个直接测试，二值符号分析覆盖 2³³ 个当前状态和复位输入组合 |
| [alu8](alu8.v) | `op` 从 0 到 3 依次为加、减、与、异或，输出低 8 位 | 109 个逻辑单元，穷举 262,144 个输入组合 |
| [select4](select4.v) | 四位加法或异或，另输出相等标志 | 先引用后赋值，多条连线、两个输出端口组，由独立脚本按门引脚复算 512 组输入 |

## 复用或查询

发行版在 Windows 下用 `.\siliconforge.exe`，Linux 下用 `./siliconforge`。以下为 Windows 示例。

```powershell
.\siliconforge.exe db status rtl-demo/counter32/run/db
.\siliconforge.exe db query rtl-demo/counter32/run/db timing:setup 5
.\siliconforge.exe db query rtl-demo/counter32/run/db pin:u_dff_31/D 4
.\siliconforge.exe db query rtl-demo/alu8/run/db timing:hold 5
.\siliconforge.exe db build rtl-demo/alu8/project.json alu8-second-run
```

每份工程的 `run/build/` 含 `mapped.v`、`layout.gds` 和 `timing.json`。修订 r4 固定布线版图，r5 在其上加入时序证据。关键路径列表按顺序记录经过的端口及引脚，使用相同对象 ID 可回查 r4 的物理落点。

本例周期为 2 ns。计数器采用理想时钟输入，组合 ALU 使用虚拟时钟。脚本另在临时副本内把 ALU 周期改成 0.5 ns，验证约束摘要失配会被拒绝，正式更新摘要后同一网表和版图会产生负建立裕量。合成时序模型仅用于测试数据衔接和错误处理。没有执行工艺填充、DRC、LVS、ERC 或签核。

## 层次设计

`pipe32.v` 含三级模块树。运行 `python -B scripts/verify_digital.py --out digital` 后，可用 `siliconforge db query digital/pipe32/run/db rtl:pipe32.execute.math` 查看实例连接。较大源码为 `rf32.v`、`fifo16.v` 和 `rvmini.v`，使用范围和接口见[数字流程](../../docs/digital.md)。

## English quick start

Run `python -B scripts/verify_rtl.py --out rtl-demo` from the unpacked release directory. Each design includes a self-contained project file, a revisioned database and a detached build. Inspect `timing:setup` or `timing:hold` at revision 5. The sample uses synthetic cells and estimated delays. Physical verification requires a separate qualified flow.
