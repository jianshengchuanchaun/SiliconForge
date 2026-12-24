// Sixteen 32-bit words. Each request uses the pre-edge full/empty flags.
module fifo16 (
    input wire clk, rst, push, pop,
    input wire [31:0] din,
    output wire [31:0] dout,
    output wire full, empty
);
    reg [31:0] word0, word1, word2, word3, word4, word5, word6, word7, word8, word9, word10, word11, word12, word13, word14, word15;
    reg [4:0] wr, rd;
    wire [31:0] front;
    wire [3:0] raddr;
    wire put, take;
    assign raddr = rd[3:0];
    assign full = (wr[3:0] == rd[3:0]) & (wr[4] ^ rd[4]);
    assign empty = wr == rd;
    assign put = push & ~full;
    assign take = pop & ~empty;
    fifo16_read head (
        .index(raddr), .value(front),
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
        .word15(word15)
    );
    assign dout = empty ? 32'd0 : front;
    always @(posedge clk) begin
        if (rst) begin
            word0 <= 32'd0;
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
            wr <= 5'd0;
            rd <= 5'd0;
        end else begin
            word0 <= put & (wr[3:0] == 4'd0) ? din : word0;
            word1 <= put & (wr[3:0] == 4'd1) ? din : word1;
            word2 <= put & (wr[3:0] == 4'd2) ? din : word2;
            word3 <= put & (wr[3:0] == 4'd3) ? din : word3;
            word4 <= put & (wr[3:0] == 4'd4) ? din : word4;
            word5 <= put & (wr[3:0] == 4'd5) ? din : word5;
            word6 <= put & (wr[3:0] == 4'd6) ? din : word6;
            word7 <= put & (wr[3:0] == 4'd7) ? din : word7;
            word8 <= put & (wr[3:0] == 4'd8) ? din : word8;
            word9 <= put & (wr[3:0] == 4'd9) ? din : word9;
            word10 <= put & (wr[3:0] == 4'd10) ? din : word10;
            word11 <= put & (wr[3:0] == 4'd11) ? din : word11;
            word12 <= put & (wr[3:0] == 4'd12) ? din : word12;
            word13 <= put & (wr[3:0] == 4'd13) ? din : word13;
            word14 <= put & (wr[3:0] == 4'd14) ? din : word14;
            word15 <= put & (wr[3:0] == 4'd15) ? din : word15;
            wr <= put ? wr + 5'd1 : wr;
            rd <= take ? rd + 5'd1 : rd;
        end
    end
endmodule

module fifo16_read (
    input wire [3:0] index,
    input wire [31:0] word0, word1, word2, word3, word4, word5, word6, word7, word8, word9, word10, word11, word12, word13, word14, word15,
    output wire [31:0] value
);
    wire [31:0] level0_0, level0_1, level0_2, level0_3, level0_4, level0_5, level0_6, level0_7;
    assign level0_0 = index[0] ? word1 : word0;
    assign level0_1 = index[0] ? word3 : word2;
    assign level0_2 = index[0] ? word5 : word4;
    assign level0_3 = index[0] ? word7 : word6;
    assign level0_4 = index[0] ? word9 : word8;
    assign level0_5 = index[0] ? word11 : word10;
    assign level0_6 = index[0] ? word13 : word12;
    assign level0_7 = index[0] ? word15 : word14;
    wire [31:0] level1_0, level1_1, level1_2, level1_3;
    assign level1_0 = index[1] ? level0_1 : level0_0;
    assign level1_1 = index[1] ? level0_3 : level0_2;
    assign level1_2 = index[1] ? level0_5 : level0_4;
    assign level1_3 = index[1] ? level0_7 : level0_6;
    wire [31:0] level2_0, level2_1;
    assign level2_0 = index[2] ? level1_1 : level1_0;
    assign level2_1 = index[2] ? level1_3 : level1_2;
    assign value = index[3] ? level2_1 : level2_0;
endmodule
