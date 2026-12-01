use crate::{Diagnostic, Span, Type};
use alloc::{boxed::Box, string::String, vec::Vec};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token<'a> {
    pub text: &'a str,
    pub at: Span,
}
pub fn lex(s: &str) -> Result<Vec<Token<'_>>, Diagnostic> {
    let mut tokens = Vec::new();
    let (mut i, mut line, mut column) = (0, 1, 1);
    let b = s.as_bytes();
    while i < b.len() {
        let at = Span { line, column };
        let start = i;
        match b[i] {
            b'\n' => {
                i += 1;
                line += 1;
                column = 1;
                continue;
            }
            b' ' | b'\r' | b'\t' => {
                i += 1;
                column += 1;
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                    column += 1;
                }
                continue;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
            }
            c if c.is_ascii_digit() => {
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            _ if ["->", "==", "!=", "<=", ">=", "&&", "||"]
                .iter()
                .any(|op| s[i..].starts_with(op)) =>
            {
                i += 2
            }
            c if b"(){}[];,:+-*/%!=<>".contains(&c) => i += 1,
            _ => return Err(at.error("unexpected character")),
        }
        if tokens.len() >= 8192 {
            return Err(at.error("token limit exceeded"));
        }
        tokens.push(Token {
            at,
            text: &s[start..i],
        });
        column += i - start;
    }
    tokens.push(Token {
        at: Span { line, column },
        text: "",
    });
    Ok(tokens)
}

#[derive(Debug)]
pub struct Function {
    pub name: String,
    pub at: Span,
    pub params: Vec<(String, Type)>,
    pub result: Type,
    pub body: Vec<Stmt>,
}
#[derive(Debug)]
pub struct Stmt {
    pub at: Span,
    pub kind: Statement,
}
#[derive(Debug)]
pub enum Statement {
    Let(String, bool, Option<Type>, Option<Expr>),
    Assign(Expr, Expr),
    Eval(Expr),
    Return(Option<Expr>),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
}
pub use common::Bin;
#[derive(Debug)]
pub struct Expr {
    pub at: Span,
    pub kind: Expression,
    height: usize,
}
#[derive(Debug)]
pub enum Expression {
    Int(i64),
    Bool(bool),
    Name(String),
    Array(Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    Unary(bool, Box<Expr>),
    Binary(Bin, Box<Expr>, Box<Expr>),
}
pub fn parse(source: &str) -> Result<Vec<Function>, Diagnostic> {
    let mut p = Parser {
        tokens: lex(source)?,
        i: 0,
        depth: 0,
    };
    let mut functions = Vec::new();
    while p.peek() != "" {
        if functions.len() == 64 {
            return Err(p.at().error("function limit exceeded"));
        }
        functions.push(p.function()?);
    }
    Ok(functions)
}
struct Parser<'a> {
    tokens: Vec<Token<'a>>,
    i: usize,
    depth: usize,
}
type R<T> = Result<T, Diagnostic>;
impl<'a> Parser<'a> {
    fn peek(&self) -> &'a str {
        self.tokens[self.i].text
    }
    fn at(&self) -> Span {
        self.tokens[self.i].at
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.peek() == s {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn need(&mut self, s: &str) -> R<()> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(self.at().error(alloc::format!("expected '{s}'")))
        }
    }
    fn name(&mut self) -> R<String> {
        let s = self.peek();
        if s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && ![
                "fn", "let", "mut", "if", "else", "while", "return", "true", "false", "void",
                "bool", "i64",
            ]
            .contains(&s)
        {
            self.i += 1;
            Ok(s.into())
        } else {
            Err(self.at().error("expected identifier"))
        }
    }
    fn ty(&mut self) -> R<Type> {
        if self.eat("i64") {
            Ok(Type::I64)
        } else if self.eat("bool") {
            Ok(Type::Bool)
        } else if self.eat("void") {
            Ok(Type::Void)
        } else {
            self.need("[")?;
            self.need("i64")?;
            self.need(";")?;
            let n = self
                .peek()
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=256).contains(n))
                .ok_or_else(|| self.at().error("array length must be 1..256"))?;
            self.i += 1;
            self.need("]")?;
            Ok(Type::Array(n))
        }
    }
    fn function(&mut self) -> R<Function> {
        let at = self.at();
        self.need("fn")?;
        let name = self.name()?;
        self.need("(")?;
        let mut params = Vec::new();
        if !self.eat(")") {
            loop {
                let n = self.name()?;
                self.need(":")?;
                params.push((n, self.ty()?));
                if self.eat(")") {
                    break;
                }
                self.need(",")?;
            }
        }
        let result = if self.eat("->") {
            self.ty()?
        } else {
            Type::Void
        };
        Ok(Function {
            name,
            at,
            params,
            result,
            body: self.block()?,
        })
    }
    fn enter(&mut self) -> R<()> {
        self.depth += 1;
        if self.depth > 32 {
            Err(self.at().error("syntax nesting limit exceeded"))
        } else {
            Ok(())
        }
    }
    fn block(&mut self) -> R<Vec<Stmt>> {
        self.enter()?;
        self.need("{")?;
        let mut body = Vec::new();
        while !self.eat("}") {
            body.push(self.statement()?);
        }
        self.depth -= 1;
        Ok(body)
    }
    fn statement(&mut self) -> R<Stmt> {
        let at = self.at();
        let kind = if self.eat("if") {
            let c = self.expr(1)?;
            let yes = self.block()?;
            let no = if self.eat("else") {
                self.block()?
            } else {
                Vec::new()
            };
            Statement::If(c, yes, no)
        } else if self.eat("while") {
            Statement::While(self.expr(1)?, self.block()?)
        } else {
            let kind = if self.eat("let") {
                let m = self.eat("mut");
                let n = self.name()?;
                let t = if self.eat(":") {
                    Some(self.ty()?)
                } else {
                    None
                };
                let v = if self.eat("=") {
                    Some(self.expr(1)?)
                } else {
                    None
                };
                Statement::Let(n, m, t, v)
            } else if self.eat("return") {
                Statement::Return(if self.peek() == ";" {
                    None
                } else {
                    Some(self.expr(1)?)
                })
            } else {
                let e = self.expr(1)?;
                if self.eat("=") {
                    Statement::Assign(e, self.expr(1)?)
                } else {
                    Statement::Eval(e)
                }
            };
            self.need(";")?;
            kind
        };
        Ok(Stmt { at, kind })
    }
    fn expr(&mut self, min: u8) -> R<Expr> {
        self.enter()?;
        let at = self.at();
        let text = self.peek();
        let mut left = if self.eat("(") {
            let e = self.expr(1)?;
            self.need(")")?;
            e
        } else {
            let kind = if self.eat("true") {
                Expression::Bool(true)
            } else if self.eat("false") {
                Expression::Bool(false)
            } else if self.eat("[") {
                Expression::Array(self.args("]")?)
            } else if self.eat("-") || self.eat("!") {
                if text == "-" && self.eat("9223372036854775808") {
                    Expression::Int(i64::MIN)
                } else {
                    Expression::Unary(text == "!", Box::new(self.expr(7)?))
                }
            } else if text.starts_with(|c: char| c.is_ascii_digit()) {
                self.i += 1;
                Expression::Int(text.parse().map_err(|_| at.error("i64 literal overflow"))?)
            } else {
                let n = self.name()?;
                if self.eat("(") {
                    Expression::Call(n, self.args(")")?)
                } else {
                    Expression::Name(n)
                }
            };
            Expr::new(at, kind)?
        };
        loop {
            if self.eat("[") {
                let index = self.expr(1)?;
                self.need("]")?;
                left = Expr::new(at, Expression::Index(Box::new(left), Box::new(index)))?;
                continue;
            }
            use Bin::*;
            let (p, op) = match self.peek() {
                "||" => (1, Or),
                "&&" => (2, And),
                "==" => (3, Eq),
                "!=" => (3, Ne),
                "<" => (4, Lt),
                "<=" => (4, Le),
                ">" => (4, Gt),
                ">=" => (4, Ge),
                "+" => (5, Add),
                "-" => (5, Sub),
                "*" => (6, Mul),
                "/" => (6, Div),
                "%" => (6, Rem),
                _ => break,
            };
            if p < min {
                break;
            }
            self.i += 1;
            let right = self.expr(p + 1)?;
            left = Expr::new(at, Expression::Binary(op, Box::new(left), Box::new(right)))?;
        }
        self.depth -= 1;
        Ok(left)
    }
    fn args(&mut self, end: &str) -> R<Vec<Expr>> {
        let mut v = Vec::new();
        if !self.eat(end) {
            loop {
                v.push(self.expr(1)?);
                if self.eat(end) {
                    break;
                }
                self.need(",")?;
            }
        }
        Ok(v)
    }
}
impl Expr {
    fn new(at: Span, kind: Expression) -> R<Self> {
        use Expression::*;
        let height = 1 + match &kind {
            Array(v) | Call(_, v) => v.iter().map(|e| e.height).max().unwrap_or(0),
            Index(a, b) | Binary(_, a, b) => a.height.max(b.height),
            Unary(_, e) => e.height,
            _ => 0,
        };
        if height > 32 {
            return Err(at.error("expression depth exceeded"));
        }
        Ok(Self { at, kind, height })
    }
}
