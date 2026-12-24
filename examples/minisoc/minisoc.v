// Public, technology-independent RV32I demonstration.
// The SoC wrapper uses a behavioral 64 x 32 SRAM. For an external memory,
// instantiate mini_system directly and connect its ram_* interface.
module mini_soc #(parameter integer CLKS_PER_BIT = 868) (
    input wire clk, rst,
    input wire [7:0] gpio_in,
    output wire [7:0] gpio_out,
    output wire uart_tx, uart_busy, trap,
    output wire [3:0] cause,
    output wire [31:0] pc
);
    wire [5:0] ram_word;
    wire [3:0] ram_wstrb;
    wire ram_re;
    wire [31:0] ram_wdata, ram_rdata;
    mini_system #(.CLKS_PER_BIT(CLKS_PER_BIT)) system_bus (
        .clk(clk), .rst(rst), .gpio_in(gpio_in), .gpio_out(gpio_out),
        .uart_tx(uart_tx), .uart_busy(uart_busy), .trap(trap), .cause(cause), .pc(pc),
        .ram_word(ram_word), .ram_re(ram_re), .ram_wstrb(ram_wstrb),
        .ram_wdata(ram_wdata), .ram_rdata(ram_rdata)
    );
    mini_sram ram (
        .clk(clk), .word_addr(ram_word), .re(ram_re), .wstrb(ram_wstrb),
        .wdata(ram_wdata), .rdata(ram_rdata)
    );
endmodule

module mini_system #(parameter integer CLKS_PER_BIT = 868) (
    input wire clk, rst,
    input wire [7:0] gpio_in,
    output reg [7:0] gpio_out,
    output wire uart_tx, uart_busy, trap,
    output wire [3:0] cause,
    output wire [31:0] pc,
    output wire [5:0] ram_word,
    output wire ram_re,
    output wire [3:0] ram_wstrb,
    output wire [31:0] ram_wdata,
    input wire [31:0] ram_rdata
);
    wire [31:0] instr, addr, wdata, rdata;
    wire [3:0] wstrb;
    wire mem_we, mem_re;
    wire ram_hit = addr[31:8] == 24'h000001;
    wire gpio_sel = addr[31:2] == 30'h80;
    wire tx_sel = addr[31:2] == 30'h81;
    wire busy_sel = addr[31:2] == 30'h82;
    wire input_sel = addr[31:2] == 30'h83;
    wire tx_write = mem_we && wstrb[0] && tx_sel;

    mini_rom rom(.pc(pc), .instr(instr));
    rv32pipe cpu(
        .clk(clk), .rst(rst), .instr(instr), .rdata(rdata),
        .pc(pc), .addr(addr), .wdata(wdata), .mem_we(mem_we), .mem_re(mem_re),
        .wstrb(wstrb), .trap(trap), .cause(cause)
    );

    // Byte addresses 0x100..0x1ff. Any asserted write strobe means write.
    assign ram_word = addr[7:2];
    assign ram_re = mem_re && ram_hit;
    assign ram_wstrb = (mem_we && ram_hit) ? wstrb : 4'd0;
    assign ram_wdata = wdata;
    assign rdata = ram_re ? ram_rdata :
                   gpio_sel ? {24'd0, gpio_out} :
                   busy_sel ? {31'd0, uart_busy} :
                   input_sel ? {24'd0, gpio_in} : 32'd0;
    always @(posedge clk) begin
        if (rst)
            gpio_out <= 8'd0;
        else if (mem_we && wstrb[0] && gpio_sel)
            gpio_out <= wdata[7:0];
    end

    mini_tx #(.CLKS_PER_BIT(CLKS_PER_BIT)) serial(
        .clk(clk), .rst(rst), .start(tx_write), .data(wdata[7:0]),
        .tx(uart_tx), .busy(uart_busy)
    );
endmodule

// Only a test model. The core requires a combinational read in the same
// cycle. No reset or initial contents are assumed for the memory array.
module mini_sram (
    input wire clk, re,
    input wire [5:0] word_addr,
    input wire [3:0] wstrb,
    input wire [31:0] wdata,
    output wire [31:0] rdata
);
    reg [31:0] words [0:63];
    assign rdata = re ? words[word_addr] : 32'd0;
    always @(posedge clk) begin
        if (wstrb[0]) words[word_addr][7:0]   <= wdata[7:0];
        if (wstrb[1]) words[word_addr][15:8]  <= wdata[15:8];
        if (wstrb[2]) words[word_addr][23:16] <= wdata[23:16];
        if (wstrb[3]) words[word_addr][31:24] <= wdata[31:24];
    end
endmodule

// UART 8N1, least-significant bit first. Use a positive divisor.
// Busy writes are discarded. Software polls the status register.
module mini_tx #(parameter integer CLKS_PER_BIT = 868) (
    input wire clk, rst, start,
    input wire [7:0] data,
    output wire tx, busy
);
    localparam integer WIDTH = (CLKS_PER_BIT > 1) ? $clog2(CLKS_PER_BIT) : 1;
    reg [WIDTH-1:0] timer;
    reg [3:0] remaining;
    reg [9:0] frame;
    assign busy = remaining != 4'd0;
    assign tx = frame[0];
    always @(posedge clk) begin
        if (rst) begin
            frame <= 10'h3ff;
            timer <= 0;
            remaining <= 4'd0;
        end else if (!busy) begin
            if (start) begin
                frame <= {1'b1, data, 1'b0};
                timer <= CLKS_PER_BIT - 1;
                remaining <= 4'd10;
            end
        end else if (timer == 0) begin
            frame <= {1'b1, frame[9:1]};
            timer <= CLKS_PER_BIT - 1;
            remaining <= remaining - 4'd1;
        end else begin
            timer <= timer - 1'b1;
        end
    end
endmodule

// This listing is checked against scripts/minisoc/verify.py.
module mini_rom(input wire [31:0] pc, output reg [31:0] instr);
    always @* begin
        case (pc)
            32'h00000000: instr = 32'h10000093; // ADDI 1 0 0 256
            32'h00000004: instr = 32'h20000113; // ADDI 2 0 0 512
            32'h00000008: instr = 32'hfff00193; // ADDI 3 0 0 -1
            32'h0000000c: instr = 32'h0030a023; // SW 0 1 3 0
            32'h00000010: instr = 32'h05300213; // ADDI 4 0 0 83
            32'h00000014: instr = 32'h004080a3; // SB 0 1 4 1
            32'h00000018: instr = 32'h04600293; // ADDI 5 0 0 70
            32'h0000001c: instr = 32'h00509123; // SH 0 1 5 2
            32'h00000020: instr = 32'h0000a303; // LW 6 1 0 0
            32'h00000024: instr = 32'h004653b7; // LUI 7 0 0 1125
            32'h00000028: instr = 32'h3ff38393; // ADDI 7 7 0 1023
            32'h0000002c: instr = 32'h02731e63; // BNE 0 6 7 60
            32'h00000030: instr = 32'h0010c403; // LBU 8 1 0 1
            32'h00000034: instr = 32'h00810223; // SB 0 2 8 4
            32'h00000038: instr = 32'h00812483; // LW 9 2 0 8
            32'h0000003c: instr = 32'hfe049ee3; // BNE 0 9 0 -4
            32'h00000040: instr = 32'h00209503; // LH 10 1 0 2
            32'h00000044: instr = 32'h00a10223; // SB 0 2 10 4
            32'h00000048: instr = 32'h00812483; // LW 9 2 0 8
            32'h0000004c: instr = 32'hfe049ee3; // BNE 0 9 0 -4
            32'h00000050: instr = 32'h00c14583; // LBU 11 2 0 12
            32'h00000054: instr = 32'h03c5c593; // XORI 11 11 0 60
            32'h00000058: instr = 32'h00b10023; // SB 0 2 11 0
            32'h0000005c: instr = 32'h00014603; // LBU 12 2 0 0
            32'h00000060: instr = 32'h00b61463; // BNE 0 12 11 8
            32'h00000064: instr = 32'h00100073; // EBREAK
            32'h00000068: instr = 32'h0ee00593; // ADDI 11 0 0 238
            32'h0000006c: instr = 32'h00b10023; // SB 0 2 11 0
            32'h00000070: instr = 32'h00000073; // ECALL
            default: instr = 32'h00000000;
        endcase
    end
endmodule
