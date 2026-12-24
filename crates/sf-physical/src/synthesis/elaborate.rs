//! Exact grammar for a single counter. Every token must be consumed.
use super::{BTreeMap, BTreeSet, Counter, Result};

pub(super) fn identifier(s: &str) -> bool {
    matches!(s.as_bytes().first(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
        && s.len() <= 128
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !matches!(
            s,
            "module"
                | "endmodule"
                | "input"
                | "output"
                | "wire"
                | "reg"
                | "logic"
                | "always"
                | "always_ff"
                | "assign"
                | "if"
                | "else"
                | "begin"
                | "end"
                | "posedge"
                | "negedge"
                | "or"
                | "and"
                | "xor"
                | "not"
                | "buf"
                | "nand"
                | "nor"
                | "xnor"
                | "inout"
                | "generate"
                | "endgenerate"
                | "signed"
                | "unsigned"
                | "initial"
                | "parameter"
                | "integer"
                | "int"
                | "case"
                | "endcase"
                | "for"
                | "while"
                | "localparam"
        )
}

pub(super) struct Tokens<'a> {
    items: Vec<(usize, &'a str)>,
    pos: usize,
}

impl<'a> Tokens<'a> {
    pub(super) fn lex(source: &'a str) -> Result<Self> {
        Self::lex_at(source, false).map_err(|(_, message)| message)
    }

    pub(super) fn offset(&self) -> Option<usize> {
        self.items.get(self.pos).map(|item| item.0)
    }

    /// Preserve byte positions in the original draft, including a possible BOM.
    /// Only the draft checker accepts the extra behavioral syntax used in
    /// simulation (e.g. the public mini SoC). Keep the mapping lexer strict.
    pub(super) fn lex_at(
        source: &'a str,
        draft: bool,
    ) -> std::result::Result<Self, (usize, String)> {
        let b = source.as_bytes();
        let mut items = vec![];
        let mut i = source.len() - source.trim_start_matches('\u{feff}').len();
        while i < b.len() {
            let start = i;
            if b[i].is_ascii_whitespace() {
                i += 1;
                continue;
            }
            if b[i..].starts_with(b"//") {
                i += b[i..]
                    .iter()
                    .position(|&v| v == b'\n')
                    .unwrap_or(b.len() - i);
                continue;
            }
            if b[i..].starts_with(b"/*") {
                i += 2;
                i += b[i..]
                    .windows(2)
                    .position(|v| v == b"*/")
                    .ok_or_else(|| (start, "Unterminated RTL comment.".to_owned()))?
                    + 2;
                continue;
            }
            if b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'\'') {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'\''))
                {
                    i += 1;
                }
            } else if draft && b[i..].starts_with(b"$clog2") {
                i += b"$clog2".len();
            } else if matches!(b.get(i..i + 2), Some(b"<=" | b"=="))
                || (draft
                    && matches!(
                        b.get(i..i + 2),
                        Some(b"&&" | b"||" | b"!=" | b">=" | b"<<" | b">>")
                    ))
            {
                i += 2;
            } else if b".#(),;[]:@{}=+-~&^|?".contains(&b[i])
                || (draft && b"*/%<>!".contains(&b[i]))
            {
                i += 1;
            } else {
                return Err((start, format!("Unsupported RTL token at byte {start}.")));
            }
            items.push((start, &source[start..i]));
        }
        Ok(Self { items, pos: 0 })
    }

    /// Capture a continuous driver's RHS for a second pass once all wire
    /// widths are known. Commas in concatenations stay in the expression.
    pub(super) fn rhs(&mut self) -> Result<Self> {
        let first = self.pos;
        let mut depth = 0usize;
        while self.peek() != Some(";") && (depth > 0 || self.peek() != Some(",")) {
            match self.take()? {
                "{" => depth += 1,
                "}" => depth = depth.checked_sub(1).ok_or("Unbalanced concatenation")?,
                _ => {}
            }
        }
        if first == self.pos {
            return Err(self.error("Missing driver expression"));
        }
        Ok(Self {
            items: self.items[first..self.pos].to_vec(),
            pos: 0,
        })
    }

    pub(super) fn is_hierarchical(&self) -> bool {
        self.items
            .iter()
            .filter(|(_, s)| *s == "module")
            .nth(1)
            .is_some()
    }
    pub(super) fn is_combinational(&self) -> bool {
        self.items.iter().any(|(_, token)| *token == "assign")
    }

    pub(super) fn error(&self, msg: &str) -> String {
        let at = self
            .items
            .get(self.pos)
            .map_or_else(|| "end of RTL".into(), |e| format!("byte {}", e.0));
        format!("{msg} at {at}.")
    }
    pub(super) fn peek(&self) -> Option<&'a str> {
        self.items.get(self.pos).map(|e| e.1)
    }
    pub(super) fn take(&mut self) -> Result<&'a str> {
        let token = self.peek().ok_or_else(|| self.error("Unexpected end"))?;
        self.pos += 1;
        Ok(token)
    }
    pub(super) fn eat(&mut self, s: &str) -> bool {
        if self.peek() == Some(s) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    pub(super) fn need(&mut self, s: &str) -> Result<()> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(self.error(&format!("Expected '{s}'")))
        }
    }
    pub(super) fn name(&mut self) -> Result<String> {
        if !self.peek().is_some_and(identifier) {
            return Err(self.error("Expected a simple Verilog identifier"));
        }
        Ok(self.take()?.into())
    }
    pub(super) fn value(&mut self, parameters: &BTreeMap<String, usize>) -> Result<usize> {
        let s = self.take()?;
        if let Some(&v) = parameters.get(s) {
            return Ok(v);
        }
        literal(s)
    }
    pub(super) fn width(&mut self, parameters: &BTreeMap<String, usize>) -> Result<usize> {
        self.need("[")?;
        let mut high = self.value(parameters)?;
        if self.eat("-") {
            high = high
                .checked_sub(self.value(parameters)?)
                .ok_or("Negative register bound.")?;
        }
        self.need(":")?;
        self.need("0")?;
        self.need("]")?;
        if high >= 32 {
            return Err("Register widths must be in 1 through 32.".into());
        }
        Ok(high + 1)
    }

    pub(super) fn parameter(
        &mut self,
        overrides: &BTreeMap<String, usize>,
        params: &mut BTreeMap<String, usize>,
    ) -> Result<()> {
        self.need("parameter")?;
        if self.eat("integer") || self.eat("int") {
            self.eat("unsigned");
        }
        let key = self.name()?;
        self.need("=")?;
        let default = literal(self.take()?)?;
        let value = overrides.get(&key).copied().unwrap_or(default);
        if value == 0 || params.insert(key, value).is_some() {
            return Err("Invalid or duplicate counter parameter.".into());
        }
        Ok(())
    }
}

/// Unsigned known constants only. Reject truncation, X/Z and unsized '1
/// (which would fill the entire expression width with ones).
pub(super) fn literal(s: &str) -> Result<usize> {
    if s == "'0" {
        return Ok(0);
    }
    let (size, base, digits) = if let Some((size, literal)) = s.split_once('\'') {
        let width = if size.is_empty() {
            32
        } else {
            size.parse::<usize>().map_err(|_| "Invalid literal size.")?
        };
        let radix = match literal.as_bytes().first() {
            Some(b'b' | b'B') => 2,
            Some(b'o' | b'O') => 8,
            Some(b'd' | b'D') => 10,
            Some(b'h' | b'H') => 16,
            _ => return Err("Expected an unsigned binary, octal, decimal or hex constant.".into()),
        };
        (width, radix, &literal[1..])
    } else {
        (32, 10, s)
    };
    if size == 0 || digits.starts_with('_') {
        return Err("Invalid constant.".into());
    }
    let value = usize::from_str_radix(&digits.replace('_', ""), base)
        .map_err(|_| "Expected known integer literal.")?;
    if (usize::BITS - value.leading_zeros()) as usize > size {
        return Err("Truncated RTL literal.".into());
    }
    Ok(value)
}

#[derive(Default)]
struct Ports {
    inputs: BTreeSet<String>,
    output: Option<(String, usize)>,
}

impl Ports {
    fn group(
        &mut self,
        t: &mut Tokens<'_>,
        params: &BTreeMap<String, usize>,
        ansi: bool,
    ) -> Result<()> {
        if t.eat("input") {
            if !t.eat("wire") {
                t.eat("logic");
            }
            loop {
                if !self.inputs.insert(t.name()?) {
                    return Err("Duplicate input.".into());
                }
                if t.peek() != Some(",")
                    || (ansi
                        && t.items
                            .get(t.pos + 1)
                            .is_some_and(|v| matches!(v.1, "input" | "output")))
                {
                    break;
                }
                t.need(",")?;
            }
        } else {
            t.need("output")?;
            if !t.eat("reg") {
                t.need("logic")?;
            }
            let width = t.width(params)?;
            if self.output.replace((t.name()?, width)).is_some() {
                return Err("Only one counter output is supported.".into());
            }
        }
        Ok(())
    }
}

pub(super) fn parse(source: &str, overrides: &BTreeMap<String, usize>) -> Result<Counter> {
    let mut t = Tokens::lex(source)?;
    t.need("module")?;
    let top = t.name()?;
    let mut parameters = BTreeMap::new();
    if t.eat("#") {
        t.need("(")?;
        t.parameter(overrides, &mut parameters)?;
        t.need(")")?;
    }
    t.need("(")?;
    let mut ports = Ports::default();
    if matches!(t.peek(), Some("input" | "output")) {
        loop {
            ports.group(&mut t, &parameters, true)?;
            if !t.eat(",") {
                break;
            }
        }
        t.need(")")?;
        t.need(";")?;
    } else {
        let mut declared = BTreeSet::new();
        loop {
            if !declared.insert(t.name()?) {
                return Err("Duplicate port.".into());
            }
            if !t.eat(",") {
                break;
            }
        }
        t.need(")")?;
        t.need(";")?;
        if t.peek() == Some("parameter") {
            t.parameter(overrides, &mut parameters)?;
            t.need(";")?;
        }
        while matches!(t.peek(), Some("input" | "output")) {
            ports.group(&mut t, &parameters, false)?;
            t.need(";")?;
        }
        let mut actual = ports.inputs.clone();
        if let Some((name, _)) = &ports.output {
            actual.insert(name.clone());
        }
        if actual != declared {
            return Err("Port list and declarations disagree.".into());
        }
    }
    let (register, width) = ports.output.ok_or("Expected a vector register output.")?;
    if overrides.keys().any(|k| !parameters.contains_key(k))
        || parameters.len() > 1
        || parameters
            .keys()
            .any(|k| ports.inputs.contains(k) || *k == register)
    {
        return Err("Unknown or conflicting counter parameter.".into());
    }
    if !t.eat("always") {
        t.need("always_ff")?;
    }
    t.need("@")?;
    t.need("(")?;
    t.need("posedge")?;
    let clock = t.name()?;
    t.need(")")?;
    let outer = t.eat("begin");
    t.need("if")?;
    t.need("(")?;
    let reset = t.name()?;
    if t.eat("==") && literal(t.take()?)? != 1 {
        return Err("Expected active-high reset.".into());
    }
    t.need(")")?;
    if clock == reset
        || ports.inputs.len() != 2
        || !ports.inputs.contains(&clock)
        || !ports.inputs.contains(&reset)
        || ports.inputs.contains(&register)
    {
        return Err("Expected distinct scalar clock and reset inputs and one output.".into());
    }
    let then_block = t.eat("begin");
    t.need(&register)?;
    t.need("<=")?;
    let repeated = t.eat("{");
    if repeated {
        if t.value(&parameters)? != width {
            return Err("Reset replication must match width.".into());
        }
        t.need("{")?;
    }
    if literal(t.take()?)? != 0 {
        return Err("Counter reset value must be zero.".into());
    }
    if repeated {
        t.need("}")?;
        t.need("}")?;
    }
    t.need(";")?;
    if then_block {
        t.need("end")?;
    }
    t.need("else")?;
    let else_block = t.eat("begin");
    t.need(&register)?;
    t.need("<=")?;
    let paren = t.eat("(");
    t.need(&register)?;
    t.need("+")?;
    if literal(t.take()?)? != 1 {
        return Err("Only increment by one is supported.".into());
    }
    if paren {
        t.need(")")?;
    }
    t.need(";")?;
    if else_block {
        t.need("end")?;
    }
    if outer {
        t.need("end")?;
    }
    t.need("endmodule")?;
    if t.peek().is_some() {
        return Err(t.error("Unexpected trailing RTL"));
    }
    let outputs: Vec<_> = (0..width).map(|bit| format!("{register}{bit}")).collect();
    if outputs.iter().any(|n| ports.inputs.contains(n)) {
        return Err("Flattened port collision.".into());
    }
    Ok(Counter {
        top,
        clock,
        reset,
        register,
        outputs,
        parameters,
    })
}
