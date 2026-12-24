// Four 4-bit words, one synchronous write port and one combinational read.
module regfile (
    input wire clk, rst, we,
    input wire [1:0] waddr, raddr,
    input wire [3:0] wdata,
    output wire [3:0] rdata
);
    reg [3:0] word0, word1, word2, word3;
    assign rdata = raddr[1] ? (raddr[0] ? word3 : word2)
                            : (raddr[0] ? word1 : word0);
    always @(posedge clk) begin
        if (rst) begin
            word0 <= 4'd0;
            word1 <= 4'd0;
            word2 <= 4'd0;
            word3 <= 4'd0;
        end else begin
            word0 <= we & (waddr == 2'd0) ? wdata : word0;
            word1 <= we & (waddr == 2'd1) ? wdata : word1;
            word2 <= we & (waddr == 2'd2) ? wdata : word2;
            word3 <= we & (waddr == 2'd3) ? wdata : word3;
        end
    end
endmodule
