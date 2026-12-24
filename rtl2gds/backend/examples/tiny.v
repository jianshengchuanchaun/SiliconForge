// Two-bit ripple carry adder with scalar ports.
module tiny(input wire a0, b0, cin, a1, b1,
            output wire sum0, sum1, cout);
  wire p0, g0, h0, c1, p1, g1, h1;

  XOR2_X1 u_p0 (.A(a0), .B(b0),  .Y(p0));
  AND2_X1 u_g0 (.A(a0), .B(b0),  .Y(g0));
  XOR2_X1 u_s0 (.A(p0), .B(cin), .Y(sum0));
  AND2_X1 u_h0 (.A(p0), .B(cin), .Y(h0));
  OR2_X1  u_c1 (.A(g0), .B(h0),  .Y(c1));

  XOR2_X1 u_p1 (.A(a1), .B(b1), .Y(p1));
  AND2_X1 u_g1 (.A(a1), .B(b1), .Y(g1));
  XOR2_X1 u_s1 (.A(p1), .B(c1), .Y(sum1));
  AND2_X1 u_h1 (.A(p1), .B(c1), .Y(h1));
  OR2_X1  u_co (.A(g1), .B(h1), .Y(cout));
endmodule
