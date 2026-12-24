// Four 4-bit words. Combinational front, zero when empty.
// Each request is qualified by the flags before the rising edge.
module fifo (
    input wire clk, rst, push, pop,
    input wire [3:0] din,
    output wire [3:0] dout,
    output wire full, empty
);
    reg [3:0] word0, word1, word2, word3;
    reg [2:0] wr, rd;
    wire put, take, same;
    wire [3:0] front;
    assign same = (wr[1] == rd[1]) & (wr[0] == rd[0]);
    assign full = same & (wr[2] ^ rd[2]);
    assign empty = wr == rd;
    assign put = push & ~full;
    assign take = pop & ~empty;
    assign front = rd[1] ? (rd[0] ? word3 : word2)
                         : (rd[0] ? word1 : word0);
    assign dout = empty ? 4'd0 : front;
    always @(posedge clk) begin
        if (rst) begin
            word0 <= 4'd0;
            word1 <= 4'd0;
            word2 <= 4'd0;
            word3 <= 4'd0;
            wr <= 3'd0;
            rd <= 3'd0;
        end else begin
            word0 <= put & ~wr[1] & ~wr[0] ? din : word0;
            word1 <= put & ~wr[1] &  wr[0] ? din : word1;
            word2 <= put &  wr[1] & ~wr[0] ? din : word2;
            word3 <= put &  wr[1] &  wr[0] ? din : word3;
            wr <= put  ? wr + 3'd1 : wr;
            rd <= take ? rd + 3'd1 : rd;
        end
    end
endmodule
