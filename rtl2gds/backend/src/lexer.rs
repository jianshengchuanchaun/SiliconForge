use crate::Result;

pub(crate) struct Tokens<'a> {
    items: Vec<(usize, &'a str)>,
    pos: usize,
    last_line: usize,
}

pub(crate) fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some('a'..='z' | 'A'..='Z' | '_'))
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl<'a> Tokens<'a> {
    pub fn new(input: &'a str, lef: bool) -> Result<Self> {
        let s = input.trim_start_matches('\u{feff}');
        let b = s.as_bytes();
        let mut items = Vec::new();
        let (mut i, mut line) = (0, 1);
        while i < b.len() {
            let start = i;
            match b[i] {
                b'\n' => {
                    line += 1;
                    i += 1;
                    continue;
                }
                x if x.is_ascii_whitespace() => {
                    i += 1;
                    continue;
                }
                b'#' if lef => {
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                    continue;
                }
                b'/' if b.get(i + 1) == Some(&b'/') => {
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                    continue;
                }
                b'/' if b.get(i + 1) == Some(&b'*') => {
                    i += 2;
                    while i + 1 < b.len() && &b[i..i + 2] != b"*/" {
                        if b[i] == b'\n' {
                            line += 1;
                        }
                        i += 1;
                    }
                    if i + 1 >= b.len() {
                        return Err(format!("line {line}: unterminated comment"));
                    }
                    i += 2;
                    continue;
                }
                b'"' if lef => {
                    i += 1;
                    while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                        i += 1;
                    }
                    if b.get(i) != Some(&b'"') {
                        return Err(format!("line {line}: unterminated string"));
                    }
                    i += 1;
                }
                x if x.is_ascii_alphanumeric() || x == b'_' => {
                    i += 1;
                    while i < b.len()
                        && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || (lef && b[i] == b'.'))
                    {
                        i += 1;
                    }
                }
                b'(' | b')' | b';' | b'.' | b',' => i += 1,
                _ => {
                    return Err(format!(
                        "line {line}: unsupported character {:?}",
                        s[i..].chars().next().unwrap()
                    ))
                }
            }
            items.push((line, &s[start..i]));
        }
        Ok(Self {
            items,
            pos: 0,
            last_line: line,
        })
    }
    pub fn peek(&self) -> Option<&'a str> {
        self.items.get(self.pos).map(|it| it.1)
    }
    pub fn err(&self, reason: &str) -> String {
        let line = self.items.get(self.pos).map_or(self.last_line, |it| it.0);
        format!(
            "line {line}: {reason}, found {}",
            self.peek().unwrap_or("<EOF>")
        )
    }
    pub fn eat(&mut self, s: &str) -> bool {
        if self.peek() == Some(s) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    pub fn expect(&mut self, s: &str) -> Result<()> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(self.err(&format!("expected '{s}'")))
        }
    }
    pub fn next(&mut self) -> Result<&'a str> {
        let s = self.peek().ok_or_else(|| self.err("expected token"))?;
        self.pos += 1;
        Ok(s)
    }
    pub fn name(&mut self) -> Result<String> {
        if !self.peek().is_some_and(valid_name) {
            return Err(self.err("expected simple identifier"));
        }
        Ok(self.next()?.into())
    }
}
