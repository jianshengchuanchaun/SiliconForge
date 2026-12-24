// Unsigned register, positive edge, synchronous active-high reset.
module counter32 #(parameter integer WIDTH = 32) (
    input wire clk,
    input wire rst,
    output reg [WIDTH-1:0] q
);
    always @(posedge clk) begin
        if (rst)
            q <= {WIDTH{1'b0}};
        else
            q <= q + 1'b1;
    end
endmodule
