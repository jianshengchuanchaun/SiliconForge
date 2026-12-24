//! Syntax only. Do not flatten a partial draft, map cells, read a PDK, or
//! require every signal to have a driver just to locate an editing error.
use super::elaborate::{Tokens, identifier, literal};
use super::{Result, Serialize};

#[derive(Debug, Clone, Serialize)]
pub struct RtlDiagnostic {
    /// One-based, counted in Unicode scalar values rather than UTF-8 bytes.
    pub line: usize,
    pub column: usize,
    /// Zero-based UTF-8 position, possibly at the end of the input.
    pub byte_offset: usize,
    pub message: String,
}

/// Check the Studio Verilog subset, independently of synthesis and its
/// semantic constraints. Report the first issue, including unsupported syntax.
pub fn check_rtl(source: &str) -> std::result::Result<(), RtlDiagnostic> {
    let diagnostic = |byte_offset: usize, message: String| {
        let prefix = &source[..byte_offset];
        RtlDiagnostic {
            line: prefix.bytes().filter(|&b| b == b'\n').count() + 1,
            column: prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1,
            byte_offset,
            message,
        }
    };
    if source.len() > 1 << 20 {
        return Err(diagnostic(0, "RTL exceeds 1 MiB.".into()));
    }
    let mut t = Tokens::lex_at(source, true).map_err(|(at, message)| diagnostic(at, message))?;
    loop {
        t.module_syntax().map_err(|message| {
            let msg = message.strip_suffix(&t.error("")).unwrap_or(&message);
            diagnostic(t.offset().unwrap_or(source.len()), msg.into())
        })?;
        if t.peek().is_none() {
            return Ok(());
        }
    }
}

impl Tokens<'_> {
    fn module_syntax(&mut self) -> Result<()> {
        self.need("module")?;
        self.name()?;
        if self.eat("#") {
            self.need("(")?;
            self.parameters()?;
            self.need(")")?;
        }
        if self.eat("(") && !self.eat(")") {
            let ansi = matches!(self.peek(), Some("input" | "output" | "inout"));
            loop {
                if ansi && (self.eat("input") || self.eat("output") || self.eat("inout")) {
                    self.port_type()?;
                }
                self.name()?;
                if !self.eat(",") {
                    break;
                }
            }
            self.need(")")?;
        }
        self.need(";")?;
        while !self.eat("endmodule") {
            match self.peek() {
                None | Some("module") => return Err("Expected 'endmodule'".into()),
                Some("parameter" | "localparam") => self.parameters()?,
                Some("input" | "output" | "inout" | "wire" | "reg" | "logic") => {
                    if self.eat("input") || self.eat("output") || self.eat("inout") {
                        self.port_type()?;
                    } else {
                        self.take()?;
                        self.select(0, true)?;
                    }
                    loop {
                        self.name()?;
                        self.select(0, true)?;
                        if self.eat("=") {
                            self.expression(0)?;
                        }
                        if !self.eat(",") {
                            break;
                        }
                    }
                }
                Some("assign") => {
                    self.take()?;
                    loop {
                        self.assignment(false)?;
                        if !self.eat(",") {
                            break;
                        }
                    }
                }
                Some("always" | "always_ff" | "always_comb") => {
                    if !self.eat("always_comb") {
                        self.take()?;
                        self.event()?;
                    }
                    self.statement(0)?;
                    continue;
                }
                _ => {
                    self.name()?;
                    if self.eat("#") {
                        self.arguments()?;
                    }
                    self.name()?;
                    self.arguments()?;
                }
            }
            self.need(";")?;
        }
        Ok(())
    }

    fn arguments(&mut self) -> Result<()> {
        self.need("(")?;
        if self.eat(")") {
            return Ok(());
        }
        let named = self.peek() == Some(".");
        loop {
            if named {
                self.need(".")?;
                self.name()?;
                self.need("(")?;
            }
            self.expression(0)?;
            if named {
                self.need(")")?;
            }
            if !self.eat(",") {
                return self.need(")");
            }
        }
    }

    fn event(&mut self) -> Result<()> {
        self.need("@")?;
        if self.eat("*") {
            return Ok(());
        }
        self.need("(")?;
        if !self.eat("*") {
            loop {
                if !self.eat("posedge") {
                    self.eat("negedge");
                }
                self.name()?;
                if !self.eat("or") && !self.eat(",") {
                    break;
                }
            }
        }
        self.need(")")
    }

    fn port_type(&mut self) -> Result<()> {
        if !self.eat("reg") && !self.eat("logic") {
            self.eat("wire");
        }
        self.select(0, true)
    }

    fn parameters(&mut self) -> Result<()> {
        if !self.eat("localparam") {
            self.need("parameter")?;
        }
        loop {
            if self.eat("integer") || self.eat("int") {
                self.eat("unsigned");
            }
            self.name()?;
            self.need("=")?;
            self.expression(0)?;
            if !self.eat(",") {
                return Ok(());
            }
            self.eat("parameter");
        }
    }

    fn statement(&mut self, depth: usize) -> Result<()> {
        if depth > 96 {
            return Err("Statement nesting limit exceeded".into());
        }
        if self.eat("begin") {
            while !self.eat("end") {
                if matches!(self.peek(), None | Some("endmodule" | "else")) {
                    return Err("Expected 'end'".into());
                }
                self.statement(depth + 1)?;
            }
        } else if self.eat("if") {
            self.need("(")?;
            self.expression(0)?;
            self.need(")")?;
            self.statement(depth + 1)?;
            if self.eat("else") {
                self.statement(depth + 1)?;
            }
        } else if self.eat("case") {
            self.need("(")?;
            self.expression(0)?;
            self.need(")")?;
            let mut default = false;
            loop {
                if self.eat("default") {
                    if default {
                        return Err("Duplicate case default".into());
                    }
                    default = true;
                    self.eat(":");
                } else {
                    self.expression(0)?;
                    while self.eat(",") {
                        self.expression(0)?;
                    }
                    self.need(":")?;
                }
                self.statement(depth + 1)?;
                if self.eat("endcase") {
                    break;
                }
            }
        } else {
            self.assignment(true)?;
            self.need(";")?;
        }
        Ok(())
    }

    fn assignment(&mut self, procedural: bool) -> Result<()> {
        self.name()?;
        self.select(0, false)?;
        if !procedural || !self.eat("<=") {
            self.need("=")?;
        }
        self.expression(0)
    }

    fn select(&mut self, depth: usize, range: bool) -> Result<()> {
        while self.eat("[") {
            self.expression(depth + 1)?;
            if range || self.peek() == Some(":") {
                self.need(":")?;
                self.expression(depth + 1)?;
            }
            self.need("]")?;
        }
        Ok(())
    }

    // Validate the token sequence only. Precedence, widths and symbol
    // resolution belong to the synthesis parser. Bound recursive nesting.
    fn expression(&mut self, depth: usize) -> Result<()> {
        if depth > 96 {
            return Err("Expression nesting limit exceeded".into());
        }
        loop {
            while self.eat("~") || self.eat("-") || self.eat("+") || self.eat("!") {}
            if self.eat("$clog2") {
                self.need("(")?;
                self.expression(depth + 1)?;
                self.need(")")?;
            } else if self.eat("(") {
                self.expression(depth + 1)?;
                self.need(")")?;
            } else if self.eat("{") {
                self.expression(depth + 1)?;
                let repeated = self.eat("{");
                if repeated {
                    self.expression(depth + 1)?;
                }
                while self.eat(",") {
                    self.expression(depth + 1)?;
                }
                if repeated {
                    self.need("}")?;
                }
                self.need("}")?;
            } else if self.peek().is_some_and(identifier) {
                self.take()?;
                self.select(depth, false)?;
            } else if let Some(s) = self
                .peek()
                .filter(|s| matches!(s.as_bytes()[0], b'0'..=b'9' | b'\''))
            {
                literal(s)?;
                self.take()?;
            } else {
                return Err("Expected expression".into());
            }
            if !matches!(
                self.peek(),
                Some(
                    "&" | "|"
                        | "^"
                        | "=="
                        | "+"
                        | "-"
                        | "*"
                        | "/"
                        | "%"
                        | ">"
                        | "<"
                        | "<="
                        | ">="
                        | "!="
                        | "&&"
                        | "||"
                        | "<<"
                        | ">>"
                )
            ) {
                break;
            }
            self.take()?;
        }
        if self.eat("?") {
            self.expression(depth + 1)?;
            self.need(":")?;
            self.expression(depth + 1)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::check_rtl;

    #[test]
    fn rtl_syntax_accepts_public_projects_without_a_mapping_library() {
        for rtl in [
            include_str!("../../../../examples/counter/counter.v"),
            include_str!("../../../../examples/rtl/alu8.v"),
            include_str!("../../../../examples/rtl/pipe32.v"),
            include_str!("../../../../examples/rtl/fifo16.v"),
            include_str!("../../../../examples/rtl/rf32.v"),
            include_str!("../../../../examples/rv32i/rv32i.v"),
            include_str!("../../../../examples/rv32pipe/rv32pipe.v"),
            include_str!("../../../../examples/minisoc/minisoc.v"),
            include_str!("../../../../examples/physical/tiny.v"),
        ] {
            check_rtl(rtl).unwrap();
        }
    }

    #[test]
    fn rtl_syntax_points_to_original_unicode_source() {
        let rtl = "\u{feff}module top;\r\n/* 输入 */ assign out = ;\r\nendmodule";
        let error = check_rtl(rtl).unwrap_err();
        assert_eq!((error.line, error.column), (2, 23));
        assert_eq!(&rtl[error.byte_offset..], ";\r\nendmodule");
        let error = check_rtl("module top;\n  /* 还未写完").unwrap_err();
        assert_eq!((error.line, error.column), (2, 3));
        let error = check_rtl("module m;\n  wire a\nendmodule").unwrap_err();
        assert_eq!((error.line, error.column), (3, 1));
        assert_eq!(error.message, "Expected ';'");
    }

    #[test]
    fn rtl_syntax_rejects_bad_drafts_and_excessive_nesting() {
        for source in [
            "",
            "module m;",
            "module m(input a,); endmodule",
            "module m; assign x = (b + ); endmodule",
            "module m; assign x = a ? b; endmodule",
            "module m; assign x = 2'b3; endmodule",
            "module m; always @(posedge c) begin d <= a; endmodule",
            "module m; always @* case (sel) 0: y = a; endmodule",
            "module m; assign y = a && ; endmodule",
            "module m; child #(.W(4)) u(.a(b),); endmodule",
            "module m; child u(.p(a)); endmodule junk",
            "module m; module n; endmodule",
        ] {
            assert!(check_rtl(source).is_err(), "{source}");
        }
        assert!(check_rtl(&format!("module m; assign a = {}", "(".repeat(10000))).is_err());
        assert!(check_rtl(&" ".repeat((1 << 20) + 1)).is_err());
    }
}
