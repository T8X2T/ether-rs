//! Zero-heap streaming lexer for Bruce-compatible `.js` / `.bjs` scripts.

use heapless::String;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub pos: usize,
    pub line: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenKind {
    // Keywords
    Let,
    Var,
    Const,
    If,
    Else,
    While,
    For,
    Function,
    Return,
    Break,
    Continue,
    True,
    False,
    Null,

    // Literals & Identifiers
    Ident(String<24>),
    Int(i32),
    Str(String<64>),

    // Punctuation
    LParen,
    RParen,
    LBrace,
    RBrace,
    Comma,
    Semi,
    Dot,

    // Operators
    Assign,
    PlusAssign,
    MinusAssign,
    PlusPlus,
    MinusMinus,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Bang,
    BitAnd,
    BitOr,
    BitXor,

    Eof,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub line: u16,
}

pub struct Lexer<'a> {
    bytes: &'a [u8],
    pos: usize,
    line: u16,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
        }
    }

    pub fn save(&self) -> Cursor {
        Cursor {
            pos: self.pos,
            line: self.line,
        }
    }

    pub fn restore(&mut self, cur: Cursor) {
        self.pos = cur.pos.min(self.bytes.len());
        self.line = cur.line;
    }

    pub fn line(&self) -> u16 {
        self.line
    }

    pub fn peek(&self) -> Result<Token, u16> {
        let mut clone = Self {
            bytes: self.bytes,
            pos: self.pos,
            line: self.line,
        };
        clone.next_token()
    }

    fn peek_byte(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_next_byte(&self) -> Option<u8> {
        self.bytes.get(self.pos + 1).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.bytes.get(self.pos).copied()?;
        self.pos += 1;
        if b == b'\n' {
            self.line = self.line.saturating_add(1);
        }
        Some(b)
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            while let Some(b) = self.peek_byte() {
                if b == b' ' || b == b'\t' || b == b'\r' || b == b'\n' {
                    self.bump();
                } else {
                    break;
                }
            }
            if self.peek_byte() == Some(b'/') && self.peek_next_byte() == Some(b'/') {
                while let Some(b) = self.bump() {
                    if b == b'\n' {
                        break;
                    }
                }
                continue;
            }
            if self.peek_byte() == Some(b'/') && self.peek_next_byte() == Some(b'*') {
                self.bump();
                self.bump();
                while let Some(b) = self.bump() {
                    if b == b'*' && self.peek_byte() == Some(b'/') {
                        self.bump();
                        break;
                    }
                }
                continue;
            }
            break;
        }
    }

    pub fn next_token(&mut self) -> Result<Token, u16> {
        self.skip_ws_and_comments();
        let line = self.line;
        let Some(b) = self.peek_byte() else {
            return Ok(Token {
                kind: TokenKind::Eof,
                line,
            });
        };

        // Identifiers / keywords
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            let mut ident: String<24> = String::new();
            while let Some(c) = self.peek_byte() {
                if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' {
                    self.bump();
                    let _ = ident.push(c as char);
                } else {
                    break;
                }
            }
            let kind = match ident.as_str() {
                "let" => TokenKind::Let,
                "var" => TokenKind::Var,
                "const" => TokenKind::Const,
                "if" => TokenKind::If,
                "else" => TokenKind::Else,
                "while" => TokenKind::While,
                "for" => TokenKind::For,
                "function" => TokenKind::Function,
                "return" => TokenKind::Return,
                "break" => TokenKind::Break,
                "continue" => TokenKind::Continue,
                "true" => TokenKind::True,
                "false" => TokenKind::False,
                "null" => TokenKind::Null,
                _ => TokenKind::Ident(ident),
            };
            return Ok(Token { kind, line });
        }

        // Numbers (decimal or 0x hex)
        if b.is_ascii_digit() {
            let mut val: u64 = 0;
            if b == b'0' && matches!(self.peek_next_byte(), Some(b'x' | b'X')) {
                self.bump();
                self.bump();
                while let Some(c) = self.peek_byte() {
                    if let Some(d) = (c as char).to_digit(16) {
                        self.bump();
                        val = val.wrapping_mul(16).wrapping_add(d as u64);
                    } else if c == b'_' {
                        self.bump();
                    } else {
                        break;
                    }
                }
            } else {
                while let Some(c) = self.peek_byte() {
                    if c.is_ascii_digit() {
                        self.bump();
                        val = val.wrapping_mul(10).wrapping_add((c - b'0') as u64);
                    } else if c == b'_' {
                        self.bump();
                    } else {
                        break;
                    }
                }
                // Ignore optional fractional part (integer VM)
                if self.peek_byte() == Some(b'.')
                    && self.peek_next_byte().is_some_and(|c| c.is_ascii_digit())
                {
                    self.bump();
                    while self.peek_byte().is_some_and(|c| c.is_ascii_digit()) {
                        self.bump();
                    }
                }
            }
            return Ok(Token {
                kind: TokenKind::Int(val as i32),
                line,
            });
        }

        // Strings ('...' or "...")
        if b == b'"' || b == b'\'' {
            let quote = b;
            self.bump();
            let mut s: String<64> = String::new();
            let mut closed = false;
            while let Some(c) = self.bump() {
                if c == quote {
                    closed = true;
                    break;
                }
                if c == b'\\' {
                    let Some(esc) = self.bump() else {
                        return Err(line);
                    };
                    let mapped = match esc {
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'\\' => '\\',
                        b'"' => '"',
                        b'\'' => '\'',
                        other => other as char,
                    };
                    let _ = s.push(mapped);
                } else {
                    let _ = s.push(c as char);
                }
            }
            if !closed {
                return Err(line);
            }
            return Ok(Token {
                kind: TokenKind::Str(s),
                line,
            });
        }

        // Operators & punctuation
        self.bump();
        let kind = match b {
            b'(' => TokenKind::LParen,
            b')' => TokenKind::RParen,
            b'{' => TokenKind::LBrace,
            b'}' => TokenKind::RBrace,
            b',' => TokenKind::Comma,
            b';' => TokenKind::Semi,
            b'.' => TokenKind::Dot,
            b'*' => TokenKind::Star,
            b'/' => TokenKind::Slash,
            b'%' => TokenKind::Percent,
            b'^' => TokenKind::BitXor,
            b'+' => {
                if self.peek_byte() == Some(b'+') {
                    self.bump();
                    TokenKind::PlusPlus
                } else if self.peek_byte() == Some(b'=') {
                    self.bump();
                    TokenKind::PlusAssign
                } else {
                    TokenKind::Plus
                }
            }
            b'-' => {
                if self.peek_byte() == Some(b'-') {
                    self.bump();
                    TokenKind::MinusMinus
                } else if self.peek_byte() == Some(b'=') {
                    self.bump();
                    TokenKind::MinusAssign
                } else {
                    TokenKind::Minus
                }
            }
            b'=' => {
                if self.peek_byte() == Some(b'=') {
                    self.bump();
                    if self.peek_byte() == Some(b'=') {
                        self.bump();
                    }
                    TokenKind::Eq
                } else {
                    TokenKind::Assign
                }
            }
            b'!' => {
                if self.peek_byte() == Some(b'=') {
                    self.bump();
                    if self.peek_byte() == Some(b'=') {
                        self.bump();
                    }
                    TokenKind::Neq
                } else {
                    TokenKind::Bang
                }
            }
            b'<' => {
                if self.peek_byte() == Some(b'=') {
                    self.bump();
                    TokenKind::Le
                } else {
                    TokenKind::Lt
                }
            }
            b'>' => {
                if self.peek_byte() == Some(b'=') {
                    self.bump();
                    TokenKind::Ge
                } else {
                    TokenKind::Gt
                }
            }
            b'&' => {
                if self.peek_byte() == Some(b'&') {
                    self.bump();
                    TokenKind::AndAnd
                } else {
                    TokenKind::BitAnd
                }
            }
            b'|' => {
                if self.peek_byte() == Some(b'|') {
                    self.bump();
                    TokenKind::OrOr
                } else {
                    TokenKind::BitOr
                }
            }
            _ => return Err(line),
        };

        Ok(Token { kind, line })
    }
}
