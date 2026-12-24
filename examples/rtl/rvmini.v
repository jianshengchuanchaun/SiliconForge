// Single-cycle RV32I subset with external instruction and data ports.
// Loads sample rdata on the rising edge. Unsupported words advance PC by 4
// without a register or memory write. No exceptions or alignment handling.
module rvmini (
    input wire clk, rst,
    input wire [31:0] instr, rdata,
    output wire [31:0] pc, addr, wdata,
    output wire mem_we, mem_re
);
    reg [31:0] ip;
    wire [31:0] lhs, rhs, result, wb, next_pc;
    wire [31:0] imm_i, imm_s, imm_b, imm_j, offset, plus4;
    wire [19:0] sign;
    wire [6:0] opcode, upper;
    wire [4:0] rd, rs1, rs2;
    wire [2:0] fn;
    wire normal, add, sub, band, bor, bxor, addi, load, store, beq, jal, wr_en;

    assign pc = ip;
    assign opcode = instr[6:0];
    assign upper = instr[31:25];
    assign fn = instr[14:12];
    assign rd = instr[11:7];
    assign rs1 = instr[19:15];
    assign rs2 = instr[24:20];
    assign sign = instr[31] ? 20'hfffff : 20'd0;
    assign imm_i = {sign, instr[31:20]};
    assign imm_s = {sign, instr[31:25], instr[11:7]};
    assign imm_b = {sign, instr[7], instr[30:25], instr[11:8], 1'b0};
    assign imm_j = {sign[11:0], instr[19:12], instr[20], instr[30:21], 1'b0};
    assign normal = (opcode == 7'h33) & (upper == 7'd0);
    assign add = normal & (fn == 3'd0);
    assign sub = (opcode == 7'h33) & (upper == 7'h20) & (fn == 3'd0);
    assign band = normal & (fn == 3'd7);
    assign bor = normal & (fn == 3'd6);
    assign bxor = normal & (fn == 3'd4);
    assign addi = (opcode == 7'h13) & (fn == 3'd0);
    assign load = (opcode == 7'h03) & (fn == 3'd2);
    assign store = (opcode == 7'h23) & (fn == 3'd2);
    assign beq = (opcode == 7'h63) & (fn == 3'd0);
    assign jal = opcode == 7'h6f;
    assign wr_en = add | sub | band | bor | bxor | addi | load | jal;
    rv_bank registers(
        .clk(clk), .rst(rst), .we(wr_en), .waddr(rd),
        .raddr_a(rs1), .raddr_b(rs2), .wdata(wb), .rdata_a(lhs), .rdata_b(rhs)
    );

    assign mem_we = store & ~rst;
    assign mem_re = load & ~rst;
    assign wdata = rhs;
    assign addr = lhs + (store ? imm_s : imm_i);
    assign result = band ? (lhs & rhs) :
                    bor ? (lhs | rhs) :
                    bxor ? (lhs ^ rhs) :
                    sub ? (lhs - rhs) : (lhs + rhs);
    assign plus4 = ip + 32'd4;
    assign wb = jal ? plus4 : load ? rdata : addi ? addr : result;
    assign offset = jal ? imm_j : imm_b;
    assign next_pc = (jal | (beq & (lhs == rhs))) ? (ip + offset) : plus4;
    always @(posedge clk) begin
        if (rst) begin
            ip <= 32'd0;
        end else begin
            ip <= next_pc;
        end
    end
endmodule

// Two independent combinational reads and one synchronous write.
module rv_bank (
    input wire clk, rst, we,
    input wire [4:0] waddr, raddr_a, raddr_b,
    input wire [31:0] wdata,
    output wire [31:0] rdata_a, rdata_b
);
    reg [31:0] word1, word2, word3, word4, word5, word6, word7, word8, word9, word10, word11, word12, word13, word14, word15, word16, word17, word18, word19, word20, word21, word22, word23, word24, word25, word26, word27, word28, word29, word30, word31;
    wire [31:0] word0;
    assign word0 = 32'd0;
    rv_bank_read port_a (
        .index(raddr_a), .value(rdata_a),
        .word0(word0),
        .word1(word1),
        .word2(word2),
        .word3(word3),
        .word4(word4),
        .word5(word5),
        .word6(word6),
        .word7(word7),
        .word8(word8),
        .word9(word9),
        .word10(word10),
        .word11(word11),
        .word12(word12),
        .word13(word13),
        .word14(word14),
        .word15(word15),
        .word16(word16),
        .word17(word17),
        .word18(word18),
        .word19(word19),
        .word20(word20),
        .word21(word21),
        .word22(word22),
        .word23(word23),
        .word24(word24),
        .word25(word25),
        .word26(word26),
        .word27(word27),
        .word28(word28),
        .word29(word29),
        .word30(word30),
        .word31(word31)
    );
    rv_bank_read port_b (
        .index(raddr_b), .value(rdata_b),
        .word0(word0),
        .word1(word1),
        .word2(word2),
        .word3(word3),
        .word4(word4),
        .word5(word5),
        .word6(word6),
        .word7(word7),
        .word8(word8),
        .word9(word9),
        .word10(word10),
        .word11(word11),
        .word12(word12),
        .word13(word13),
        .word14(word14),
        .word15(word15),
        .word16(word16),
        .word17(word17),
        .word18(word18),
        .word19(word19),
        .word20(word20),
        .word21(word21),
        .word22(word22),
        .word23(word23),
        .word24(word24),
        .word25(word25),
        .word26(word26),
        .word27(word27),
        .word28(word28),
        .word29(word29),
        .word30(word30),
        .word31(word31)
    );
    always @(posedge clk) begin
        if (rst) begin
            word1 <= 32'd0;
            word2 <= 32'd0;
            word3 <= 32'd0;
            word4 <= 32'd0;
            word5 <= 32'd0;
            word6 <= 32'd0;
            word7 <= 32'd0;
            word8 <= 32'd0;
            word9 <= 32'd0;
            word10 <= 32'd0;
            word11 <= 32'd0;
            word12 <= 32'd0;
            word13 <= 32'd0;
            word14 <= 32'd0;
            word15 <= 32'd0;
            word16 <= 32'd0;
            word17 <= 32'd0;
            word18 <= 32'd0;
            word19 <= 32'd0;
            word20 <= 32'd0;
            word21 <= 32'd0;
            word22 <= 32'd0;
            word23 <= 32'd0;
            word24 <= 32'd0;
            word25 <= 32'd0;
            word26 <= 32'd0;
            word27 <= 32'd0;
            word28 <= 32'd0;
            word29 <= 32'd0;
            word30 <= 32'd0;
            word31 <= 32'd0;
        end else begin
            word1 <= we & (waddr == 5'd1) ? wdata : word1;
            word2 <= we & (waddr == 5'd2) ? wdata : word2;
            word3 <= we & (waddr == 5'd3) ? wdata : word3;
            word4 <= we & (waddr == 5'd4) ? wdata : word4;
            word5 <= we & (waddr == 5'd5) ? wdata : word5;
            word6 <= we & (waddr == 5'd6) ? wdata : word6;
            word7 <= we & (waddr == 5'd7) ? wdata : word7;
            word8 <= we & (waddr == 5'd8) ? wdata : word8;
            word9 <= we & (waddr == 5'd9) ? wdata : word9;
            word10 <= we & (waddr == 5'd10) ? wdata : word10;
            word11 <= we & (waddr == 5'd11) ? wdata : word11;
            word12 <= we & (waddr == 5'd12) ? wdata : word12;
            word13 <= we & (waddr == 5'd13) ? wdata : word13;
            word14 <= we & (waddr == 5'd14) ? wdata : word14;
            word15 <= we & (waddr == 5'd15) ? wdata : word15;
            word16 <= we & (waddr == 5'd16) ? wdata : word16;
            word17 <= we & (waddr == 5'd17) ? wdata : word17;
            word18 <= we & (waddr == 5'd18) ? wdata : word18;
            word19 <= we & (waddr == 5'd19) ? wdata : word19;
            word20 <= we & (waddr == 5'd20) ? wdata : word20;
            word21 <= we & (waddr == 5'd21) ? wdata : word21;
            word22 <= we & (waddr == 5'd22) ? wdata : word22;
            word23 <= we & (waddr == 5'd23) ? wdata : word23;
            word24 <= we & (waddr == 5'd24) ? wdata : word24;
            word25 <= we & (waddr == 5'd25) ? wdata : word25;
            word26 <= we & (waddr == 5'd26) ? wdata : word26;
            word27 <= we & (waddr == 5'd27) ? wdata : word27;
            word28 <= we & (waddr == 5'd28) ? wdata : word28;
            word29 <= we & (waddr == 5'd29) ? wdata : word29;
            word30 <= we & (waddr == 5'd30) ? wdata : word30;
            word31 <= we & (waddr == 5'd31) ? wdata : word31;
        end
    end
endmodule

module rv_bank_read (
    input wire [4:0] index,
    input wire [31:0] word0, word1, word2, word3, word4, word5, word6, word7, word8, word9, word10, word11, word12, word13, word14, word15, word16, word17, word18, word19, word20, word21, word22, word23, word24, word25, word26, word27, word28, word29, word30, word31,
    output wire [31:0] value
);
    wire [31:0] level0_0, level0_1, level0_2, level0_3, level0_4, level0_5, level0_6, level0_7, level0_8, level0_9, level0_10, level0_11, level0_12, level0_13, level0_14, level0_15;
    assign level0_0 = index[0] ? word1 : word0;
    assign level0_1 = index[0] ? word3 : word2;
    assign level0_2 = index[0] ? word5 : word4;
    assign level0_3 = index[0] ? word7 : word6;
    assign level0_4 = index[0] ? word9 : word8;
    assign level0_5 = index[0] ? word11 : word10;
    assign level0_6 = index[0] ? word13 : word12;
    assign level0_7 = index[0] ? word15 : word14;
    assign level0_8 = index[0] ? word17 : word16;
    assign level0_9 = index[0] ? word19 : word18;
    assign level0_10 = index[0] ? word21 : word20;
    assign level0_11 = index[0] ? word23 : word22;
    assign level0_12 = index[0] ? word25 : word24;
    assign level0_13 = index[0] ? word27 : word26;
    assign level0_14 = index[0] ? word29 : word28;
    assign level0_15 = index[0] ? word31 : word30;
    wire [31:0] level1_0, level1_1, level1_2, level1_3, level1_4, level1_5, level1_6, level1_7;
    assign level1_0 = index[1] ? level0_1 : level0_0;
    assign level1_1 = index[1] ? level0_3 : level0_2;
    assign level1_2 = index[1] ? level0_5 : level0_4;
    assign level1_3 = index[1] ? level0_7 : level0_6;
    assign level1_4 = index[1] ? level0_9 : level0_8;
    assign level1_5 = index[1] ? level0_11 : level0_10;
    assign level1_6 = index[1] ? level0_13 : level0_12;
    assign level1_7 = index[1] ? level0_15 : level0_14;
    wire [31:0] level2_0, level2_1, level2_2, level2_3;
    assign level2_0 = index[2] ? level1_1 : level1_0;
    assign level2_1 = index[2] ? level1_3 : level1_2;
    assign level2_2 = index[2] ? level1_5 : level1_4;
    assign level2_3 = index[2] ? level1_7 : level1_6;
    wire [31:0] level3_0, level3_1;
    assign level3_0 = index[3] ? level2_1 : level2_0;
    assign level3_1 = index[3] ? level2_3 : level2_2;
    assign value = index[4] ? level3_1 : level3_0;
endmodule
