# RV32I 五级流水线样例

[rv32pipe.v](rv32pipe.v) 实现 40 条基础整数指令。一级一拍，顺序单发射。单位为字节的独立指令与数据接口沿用[单周期示例](../rv32i/README.md)。两份 RTL 可以分别综合，顶层名和内部模块名互不冲突。

| 阶段 | 功能 |
|---|---|
| IF | 输出取指地址 `pc`，读入零等待 `instr`，默认顺序前进 4 字节 |
| ID | 双口读取整数寄存器，识别加载使用冒险，旁路同一时钟沿的写回 |
| EX | ALU、条件分支、目标和数据地址、异常判定。优先从 EX/MEM 旁路，其次从 MEM/WB 旁路 |
| MEM | 按程序顺序读写内存，小端字节使能，读返回所在的对齐字 |
| WB | 更新 x1 至 x31，报告同步异常。x0 固定为零 |

- 时钟上升沿采样。同步高电平 `rst` 清空 PC、流水寄存器和整数寄存器，并关闭访存和异常输出。
- 对紧随加载的寄存器依赖，冻结 PC 和 IF/ID 一个周期并向 EX 插入气泡。匹配条件使用主操作码里的源字段，非法子类型也可能保守停顿。加载到 x0 仍会读内存。
- 成功跳转在 EX 冲刷两条年轻指令。JALR 先清位 0。仅实际发生的跳转需要满足四字节对齐。
- `mem_re` 为 1 时由环境在当前拍按 `addr` 返回 32 位 `rdata`。仅在 `mem_we` 时按 `wstrb` 写入对应的 `wdata` 字节。闲置总线上的数值无事务含义。独立零等待端口没有待完成事务，FENCE 依靠顺序访存实现。
- `pc` 一般是推测取指地址。异常指令不写寄存器、不发起访存。EX 重定向到故障地址，等较早的指令完成后 WB 拉高 `trap` 一个周期。此时 `pc` 是故障地址，`cause` 使用 0、2、3、4、6、11 六类同步异常编码。环境可在下次取指时替换故障指令或复位，原指令未变会再次触发异常。ECALL 约定返回 11。没有实现特权态、中断、CSR、存储器实体或等待握手。
- [state-map.json](state-map.json) 记录 1,345 位状态的低位优先展开顺序。四个旁路选择信号在 ID 预计算，进入 EX 后直接选取操作数。分支比较使用五层等值与借位归约树。ALU 各路径并行计算，按互斥控制位组合。

## 复现

在源码或安装包根目录执行。需要 Python 3.10 或更高版本。第二条命令需要已编译的 SiliconForge CLI，也可以追加 `--cli PATH` 指定路径。

```sh
python -I -B scripts/rv32pipe/test_rv32pipe.py
python -I -B scripts/rv32pipe/verify.py
```

验证仅使用公开合成单元和 Python 标准库。验证器读取实际综合输出，核对门级状态端口和摘要。先对 EX 注入 131,072 组操作码与功能码组合，另加 52 个 SYSTEM 样本。再以门级电路闭环执行 ROM 和字节写 RAM，检查错误路径副作用、分支循环、非对齐读异常和修复指令后的恢复。最后按固定种子检查 16,384 个边沿的 107 位输出与 1,345 位寄存器下一状态，包含气泡里的非活跃字段。样本覆盖由程序实际计数。这些测试只覆盖二值逻辑和示例接口，无法替代独立的形式证明、物理验证或时序签核。

## English

This single-issue, in-order RV32I example implements IF, ID, EX, MEM and WB with two forwarding paths, a load-use interlock and precise synchronous traps. A taken transfer squashes both younger instructions. The supervisor can replace a faulting instruction before the next fetch. All memory accesses are little-endian and zero-wait. The commands above replay a program, exercise decoder masks and compare all gate outputs and next-state bits against a cycle model using a synthetic cell library. No private technology or third-party simulator is required.
