# MiniSoC 公开自检样例

[mini_soc](minisoc.v) 实例化 [rv32pipe](../rv32pipe/rv32pipe.v) 五级 RV32I 处理器、29 条指令的 ROM、64 × 32 位行为 SRAM、8 位 GPIO 和 UART 发送端。所有数据都来自本目录的演示代码。

## 运行

在源码或安装包根目录运行。需要 Python 3.10 或更新版本。第二条命令还需要 Yosys 或 YoWASP Yosys，支持 `--yosys PATH` 指定可执行文件。

```sh
python -I -B scripts/minisoc/test_minisoc.py
python -I -B scripts/minisoc/verify.py
```

验证脚本检查 ROM 编码并调用 Yosys 读取两份 RTL，展开层次、存储器和组合逻辑，导出单时钟 ASCII AIGER。Python 使用标准库逐拍计算整个电路的输出及下一状态，重建串行帧并检查故障路径。只在临时目录生成网表。

| 数据字节地址 | 作用 |
|---|---|
| `0x100–0x1ff` | 256 字节 SRAM，可独立写四个字节通道 |
| `0x200` | GPIO 输出，可读写低字节 |
| `0x204` | 写入 UART 低字节，忙时写入被丢弃 |
| `0x208` | UART 忙标志，位 0 为 1 表示忙 |
| `0x20c` | 读取同步 GPIO 输入低字节 |

指令地址空间独立，PC 从 0 开始。未映射数据地址读零且忽略写入。自检程序先通过 SW、SB、SH 组成 `0x004653ff` 并读回，接着从 SRAM 提取字符，轮询 UART 发送 `SF`。最后将 GPIO 输入与 `0x3c` 异或，写入输出并读回。成功时在 `0x64` 执行 EBREAK，失败时输出 `0xee` 并在 `0x70` 执行 ECALL。测试在第一次异常处停止。

UART 采用 8N1，最低位先发。默认 `CLKS_PER_BIT=868`，按 100 MHz 目标时钟计算约 115,207 波特。测试为缩短时间使用 4 拍每位。两组冷启动将未初始化寄存器分别设为全零和全一，GPIO 输入分别为 `0x99` 和 `0x56`，应得到 `0xa5` 和 `0x6a`。第三组直接测试 `mini_system` 的外置 SRAM 接口，把读数据固定为 0，检查程序能否识别故障并禁止发送。

## 替换存储器与适用边界

可直接实例化 `mini_system` 并连接外部存储器。字地址为 `ram_word[5:0]`，`ram_re` 有效时必须在当拍组合返回 `ram_rdata`。上升沿按 `ram_wstrb[3:0]` 更新 `ram_wdata` 对应字节。同步读宏需要增加握手与流水停顿机制。默认模型不初始化存储阵列。真实异步 GPIO 输入需要同步电路。

处理器可由 SiliconForge 原生前端综合。此样例的 SoC 外层还使用参数、数组、分片写、组合过程、case 和计数器位宽函数，目前需通过 Yosys 处理。自检仅覆盖二值功能，组合逻辑的未定义常量由 Yosys 置零。完整 SoC 尚未接入实际 SRAM 宏、IO 单元或工艺实现，测试结果不包含 100 MHz 时序和版图签核。

## English

MiniSoC combines the five-stage core with a ROM, byte-write SRAM model, GPIO and UART TX. The program checks memory, sends `SF` over 8N1, then checks GPIO readback. The Python test lowers the complete design with Yosys, evaluates the Boolean circuit edge by edge and injects a stuck-zero external read bus. Use `mini_system` for an external asynchronous-read, synchronous-write memory. Synchronous-read macros require a latency adapter. This is a functional example without technology mapping or physical signoff.
