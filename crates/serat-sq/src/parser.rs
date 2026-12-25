//! Recursive descent over sq.ebnf. The first syntax error is the only one reported.
//! Recursion is bounded by [`limits::NESTING`], so no input can exhaust the stack.

use serat_core::{ByteRange, coerce};

use crate::ast::{
    Clause, Expr, ExprKind, FieldRef, LetValue, Query, Rollup, SelectItem, SortKey, Source, Target,
    View,
};
use crate::diag::{Code, Diagnostic};
use crate::lexer::{Tok, Token};
use crate::limits;

const VIEWS: [&str; 5] = ["table", "list", "board", "calendar", "gallery"];

type Result<T> = std::result::Result<T, Diagnostic>;

pub(crate) fn parse(text: &str, tokens: &[Token]) -> Result<Query> {
    Parser {
        text,
        tokens,
        pos: 0,
        depth: 0,
    }
    .query()
}

struct Parser<'a> {
    text: &'a str,
    /// Ends in [`Tok::End`].
    tokens: &'a [Token],
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn token(&self) -> &'a Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek(&self, ahead: usize) -> &'a Tok {
        &self.tokens[(self.pos + ahead).min(self.tokens.len() - 1)].tok
    }

    fn span(&self) -> ByteRange {
        self.token().span
    }

    /// The source text of the current token.
    fn word(&self) -> &'a str {
        let span = self.span();
        &self.text[span.start..span.end]
    }

    fn last_end(&self) -> usize {
        self.tokens[self.pos.saturating_sub(1)].span.end
    }

    fn bump(&mut self) -> &'a Token {
        let token = self.token();
        if token.tok != Tok::End {
            self.pos += 1;
        }
        token
    }

    fn fail<T>(&self, expected: &str) -> Result<T> {
        Err(Diagnostic::new(
            Code::SyntaxError,
            self.span(),
            format!("expected {expected}"),
        ))
    }

    fn is_keyword(&self, word: &str) -> bool {
        matches!(self.peek(0), Tok::Keyword(k) if *k == word)
    }

    fn is_punct(&self, p: &str) -> bool {
        matches!(self.peek(0), Tok::Punct(q) if *q == p)
    }

    fn keyword(&mut self, word: &str) -> bool {
        let found = self.is_keyword(word);
        if found {
            self.bump();
        }
        found
    }

    fn punct(&mut self, p: &str) -> bool {
        let found = self.is_punct(p);
        if found {
            self.bump();
        }
        found
    }

    fn expect_punct(&mut self, p: &str) -> Result<()> {
        if self.punct(p) {
            Ok(())
        } else {
            self.fail(&format!("`{p}`"))
        }
    }

    /// A bare name equal to `word`: a word with a meaning in one place only.
    fn is_name(&self, word: &str) -> bool {
        *self.peek(0) == Tok::Name && self.word() == word
    }

    fn name(&mut self) -> Result<(String, ByteRange)> {
        let span = self.span();
        let name = match self.peek(0) {
            Tok::Name => self.word().to_owned(),
            Tok::Quoted(name) => name.clone(),
            _ => return self.fail("a name"),
        };
        self.bump();
        Ok((name, span))
    }

    fn string(&mut self) -> Result<String> {
        match self.peek(0) {
            Tok::Str(value) => {
                let value = value.clone();
                self.bump();
                Ok(value)
            }
            _ => self.fail("a string"),
        }
    }

    fn enter(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > limits::NESTING {
            return Err(Diagnostic::new(
                Code::TooLarge,
                self.span(),
                "nested too deeply",
            ));
        }
        Ok(())
    }

    fn query(&mut self) -> Result<Query> {
        if !self.keyword("from") {
            return self.fail("`from`");
        }
        let tasks = self.is_name("tasks");
        let source = if tasks {
            self.bump();
            if self.keyword("in") {
                Some(self.source()?)
            } else {
                None
            }
        } else {
            Some(self.source()?)
        };
        let mut q = Query {
            tasks,
            source,
            body: Vec::new(),
            group: Vec::new(),
            select: Vec::new(),
            sort: Vec::new(),
            limit: None,
            view: None,
        };
        loop {
            if self.keyword("where") {
                q.body.push(Clause::Where(self.expr()?));
            } else if self.keyword("let") {
                let (name, span) = self.name()?;
                self.expect_punct("=")?;
                let value = if self.is_name("rollup") && *self.peek(1) == Tok::Punct("(") {
                    LetValue::Rollup(Box::new(self.rollup()?))
                } else {
                    LetValue::Expr(self.expr()?)
                };
                q.body.push(Clause::Let { name, span, value });
            } else {
                break;
            }
        }
        if self.keyword("group") {
            if !self.keyword("by") {
                return self.fail("`by`");
            }
            loop {
                q.group.push(self.expr()?);
                if !self.punct(",") {
                    break;
                }
            }
        }
        if self.keyword("select") {
            loop {
                let expr = self.expr()?;
                let heading = if self.is_keyword("as") && matches!(self.peek(1), Tok::Str(_)) {
                    self.bump();
                    Some(self.string()?)
                } else {
                    None
                };
                q.select.push(SelectItem { expr, heading });
                if !self.punct(",") {
                    break;
                }
            }
        }
        if self.keyword("sort") {
            loop {
                let expr = self.expr()?;
                let desc = self.keyword("desc");
                if !desc {
                    self.keyword("asc");
                }
                q.sort.push(SortKey { expr, desc });
                if !self.punct(",") {
                    break;
                }
            }
        }
        if self.keyword("limit") {
            let limit = match self.peek(0) {
                Tok::Number(n) if *n >= 1.0 && self.word().bytes().all(|b| b.is_ascii_digit()) => {
                    self.word().parse().unwrap_or(u64::MAX)
                }
                _ => return self.fail("a whole number, at least 1"),
            };
            self.bump();
            q.limit = Some(limit);
        }
        if self.keyword("as") {
            q.view = Some(self.view()?);
        }
        if *self.peek(0) != Tok::End {
            return self.fail("the next clause or the end of the query");
        }
        Ok(q)
    }

    fn view(&mut self) -> Result<View> {
        let span = self.span();
        if !(*self.peek(0) == Tok::Name && VIEWS.contains(&self.word())) {
            return self.fail("table, list, board, calendar or gallery");
        }
        let kind = self.word().to_owned();
        self.bump();
        let on = if self.is_name("on") {
            self.bump();
            Some(self.expr()?)
        } else {
            None
        };
        let group = if self.keyword("group") {
            if !self.keyword("by") {
                return self.fail("`by`");
            }
            Some(self.expr()?)
        } else {
            None
        };
        Ok(View {
            kind,
            span,
            on,
            group,
        })
    }

    fn source(&mut self) -> Result<Source> {
        let mut any = vec![self.source_and()?];
        while self.keyword("or") {
            any.push(self.source_and()?);
        }
        Ok(one_or(any, Source::Or))
    }

    fn source_and(&mut self) -> Result<Source> {
        let mut all = vec![self.source_not()?];
        while self.keyword("and") {
            all.push(self.source_not()?);
        }
        Ok(one_or(all, Source::And))
    }

    fn source_not(&mut self) -> Result<Source> {
        if self.keyword("not") {
            self.enter()?;
            let inner = self.source_not()?;
            self.depth -= 1;
            return Ok(Source::Not(Box::new(inner)));
        }
        if self.punct("(") {
            self.enter()?;
            let inner = self.source()?;
            self.expect_punct(")")?;
            self.depth -= 1;
            return Ok(inner);
        }
        if let Tok::Tag(tag) = self.peek(0) {
            let tag = tag.clone();
            self.bump();
            return Ok(Source::Tag(tag));
        }
        if *self.peek(0) != Tok::Name {
            return self.fail("a source");
        }
        let span = self.span();
        match self.word() {
            "type" => {
                self.bump();
                self.expect_punct(":")?;
                let name_span = self.span();
                let name = if let Tok::Str(s) = self.peek(0) {
                    let s = s.clone();
                    self.bump();
                    s
                } else {
                    self.name()?.0
                };
                Ok(Source::Type {
                    name,
                    name_span,
                    span: ByteRange::new(span.start, name_span.end.max(span.end)),
                })
            }
            "folder" => {
                self.bump();
                self.expect_punct(":")?;
                Ok(Source::Folder(self.string()?))
            }
            "notes" => {
                self.bump();
                Ok(Source::Notes)
            }
            "assets" => {
                self.bump();
                Ok(Source::Assets)
            }
            word @ ("backlinks" | "outlinks") => {
                self.bump();
                self.expect_punct("(")?;
                let span = self.span();
                let link = match self.peek(0) {
                    Tok::Link(target) => Some(target.clone()),
                    Tok::Keyword("this") => None,
                    _ => return self.fail("`[[link]]` or `this`"),
                };
                self.bump();
                self.expect_punct(")")?;
                let target = Target { link, span };
                Ok(if word == "backlinks" {
                    Source::Backlinks(target)
                } else {
                    Source::Outlinks(target)
                })
            }
            _ => self.fail("a source"),
        }
    }

    fn rollup(&mut self) -> Result<Rollup> {
        let start = self.span().start;
        self.bump();
        self.expect_punct("(")?;
        let out = if self.is_name("out") {
            true
        } else if self.is_keyword("in") {
            false
        } else {
            return self.fail("`out` or `in`");
        };
        self.bump();
        let mut tasks = false;
        let mut filter = None;
        let mut field = None;
        let mut dot = self.punct(".");
        if dot && self.is_name("tasks") {
            self.bump();
            tasks = true;
            dot = false;
        }
        if !dot {
            if self.punct("[") {
                self.enter()?;
                filter = Some(self.expr()?);
                self.expect_punct("]")?;
                self.depth -= 1;
            }
            dot = self.punct(".");
        }
        if dot {
            let start = self.span().start;
            let file = self.is_name("file") && *self.peek(1) == Tok::Punct(".");
            if file {
                self.bump();
                self.bump();
            }
            let (name, span) = self.name()?;
            field = Some(FieldRef {
                note: false,
                file,
                this: false,
                name,
                span: ByteRange::new(start, span.end),
            });
        }
        self.expect_punct(",")?;
        let agg_span = self.span();
        if !(*self.peek(0) == Tok::Name
            && matches!(self.word(), "sum" | "count" | "min" | "max" | "avg"))
        {
            return self.fail("sum, count, min, max or avg");
        }
        let agg = self.word().to_owned();
        self.bump();
        if field.is_none() && agg != "count" {
            return Err(Diagnostic::new(
                Code::SyntaxError,
                agg_span,
                "only count goes without a field",
            ));
        }
        self.expect_punct(")")?;
        Ok(Rollup {
            out,
            tasks,
            filter,
            field,
            agg,
            span: ByteRange::new(start, self.last_end()),
        })
    }

    fn expr(&mut self) -> Result<Expr> {
        let start = self.span().start;
        let mut any = vec![self.and_expr()?];
        while self.keyword("or") {
            any.push(self.and_expr()?);
        }
        self.chain(any, ExprKind::Or, start)
    }

    fn and_expr(&mut self) -> Result<Expr> {
        let start = self.span().start;
        let mut all = vec![self.not_expr()?];
        while self.keyword("and") {
            all.push(self.not_expr()?);
        }
        self.chain(all, ExprKind::And, start)
    }

    fn chain(
        &self,
        mut of: Vec<Expr>,
        join: fn(Vec<Expr>) -> ExprKind,
        start: usize,
    ) -> Result<Expr> {
        match of.pop() {
            Some(only) if of.is_empty() => Ok(only),
            last => {
                of.extend(last);
                self.operands(of.len())?;
                self.node(join(of), start)
            }
        }
    }

    fn operands(&self, count: usize) -> Result<()> {
        if count > limits::OPERANDS {
            return Err(self.too_large("too many operands"));
        }
        Ok(())
    }

    fn too_large(&self, message: &str) -> Diagnostic {
        let end = self.last_end();
        let start = self.tokens[self.pos.saturating_sub(1)].span.start;
        Diagnostic::new(Code::TooLarge, ByteRange::new(start, end), message)
    }

    /// Every composite node, so that no later pass can recurse without bound.
    fn node(&self, kind: ExprKind, start: usize) -> Result<Expr> {
        let e = Expr::new(kind, ByteRange::new(start, self.last_end()));
        if e.depth > limits::DEPTH {
            return Err(self.too_large("the expression is too deep"));
        }
        Ok(e)
    }

    fn not_expr(&mut self) -> Result<Expr> {
        let start = self.span().start;
        if self.keyword("not") {
            self.enter()?;
            let inner = self.not_expr()?;
            self.depth -= 1;
            return self.node(ExprKind::Not(Box::new(inner)), start);
        }
        self.comparison()
    }

    fn comparison(&mut self) -> Result<Expr> {
        let start = self.span().start;
        let left = self.sum()?;
        let op = match self.peek(0) {
            Tok::Punct(p @ ("=" | "!=" | "<" | "<=" | ">" | ">=")) => Some(*p),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let right = self.sum()?;
            return self.node(
                ExprKind::Compare(Box::new(left), op, Box::new(right)),
                start,
            );
        }
        if self.keyword("has") {
            let right = match self.peek(0) {
                Tok::Tag(tag) => {
                    let tag = tag.clone();
                    let span = self.bump().span;
                    Expr::new(ExprKind::Tag(tag), span)
                }
                _ => self.literal()?,
            };
            return self.node(ExprKind::Has(Box::new(left), Box::new(right)), start);
        }
        if self.keyword("in") {
            self.expect_punct("(")?;
            let mut list = vec![self.literal()?];
            while self.punct(",") {
                list.push(self.literal()?);
            }
            self.expect_punct(")")?;
            return self.node(ExprKind::In(Box::new(left), list), start);
        }
        Ok(left)
    }

    fn literal(&mut self) -> Result<Expr> {
        let span = self.span();
        let kind = match self.peek(0) {
            Tok::Str(s) => ExprKind::Str(s.clone()),
            Tok::Number(n) => ExprKind::Num(*n),
            Tok::Date => {
                let day = self.word();
                if coerce::date(day).is_none() {
                    return Err(Diagnostic::new(
                        Code::BadDate,
                        span,
                        "not a day of the calendar",
                    ));
                }
                ExprKind::Date(day.to_owned())
            }
            _ => return self.fail("a literal"),
        };
        self.bump();
        Ok(Expr::new(kind, span))
    }

    fn sum(&mut self) -> Result<Expr> {
        let start = self.span().start;
        let first = self.product()?;
        let mut rest = Vec::new();
        while let Tok::Punct(op @ ("+" | "-")) = self.peek(0) {
            let op = *op;
            self.bump();
            let term = if let Tok::Duration(n, unit) = self.peek(0) {
                let (n, unit) = (*n, *unit);
                let span = self.bump().span;
                Expr::new(ExprKind::Duration(n, unit), span)
            } else {
                self.product()?
            };
            rest.push((op, term));
        }
        if rest.is_empty() {
            return Ok(first);
        }
        self.operands(rest.len() + 1)?;
        self.node(ExprKind::Sum(Box::new(first), rest), start)
    }

    fn product(&mut self) -> Result<Expr> {
        let start = self.span().start;
        let first = self.unary()?;
        let mut rest = Vec::new();
        while let Tok::Punct(op @ ("*" | "/")) = self.peek(0) {
            let op = *op;
            self.bump();
            rest.push((op, self.unary()?));
        }
        if rest.is_empty() {
            return Ok(first);
        }
        self.operands(rest.len() + 1)?;
        self.node(ExprKind::Product(Box::new(first), rest), start)
    }

    fn unary(&mut self) -> Result<Expr> {
        let start = self.span().start;
        if self.punct("-") {
            self.enter()?;
            let inner = self.unary()?;
            self.depth -= 1;
            return self.node(ExprKind::Neg(Box::new(inner)), start);
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr> {
        let span = self.span();
        let start = span.start;
        match self.peek(0) {
            Tok::Str(_) | Tok::Number(_) | Tok::Date => self.literal(),
            Tok::Keyword(word @ ("true" | "false")) => {
                let value = *word == "true";
                self.bump();
                self.node(ExprKind::Bool(value), start)
            }
            // Meaningful only as the target of links_to; the typechecker says so.
            Tok::Link(target) => {
                let target = target.clone();
                self.bump();
                self.node(ExprKind::Link(target), start)
            }
            Tok::Keyword("this") => {
                self.bump();
                if !self.punct(".") {
                    return self.node(ExprKind::This, start);
                }
                self.field_ref(start, false, true)
            }
            Tok::Punct("(") => {
                self.bump();
                self.enter()?;
                let mut inner = self.expr()?;
                self.expect_punct(")")?;
                self.depth -= 1;
                inner.span = ByteRange::new(start, self.last_end());
                Ok(inner)
            }
            Tok::Name | Tok::Quoted(_) if *self.peek(1) == Tok::Punct("(") => {
                if self.is_name("rollup") {
                    return self.fail("a value; a rollup is a let definition");
                }
                if *self.peek(0) != Tok::Name {
                    return self.fail("a function name");
                }
                let name = self.word().to_owned();
                self.bump();
                self.bump();
                self.enter()?;
                let mut args = Vec::new();
                if !self.punct(")") {
                    loop {
                        args.push(self.expr()?);
                        if !self.punct(",") {
                            break;
                        }
                    }
                    self.expect_punct(")")?;
                }
                self.depth -= 1;
                self.node(
                    ExprKind::Call {
                        name,
                        name_span: span,
                        args,
                    },
                    start,
                )
            }
            Tok::Name | Tok::Quoted(_) => {
                let note = self.is_name("note") && *self.peek(1) == Tok::Punct(".");
                if note {
                    self.bump();
                    self.bump();
                }
                self.field_ref(start, note, false)
            }
            _ => self.fail("a value"),
        }
    }

    fn field_ref(&mut self, start: usize, note: bool, this: bool) -> Result<Expr> {
        let file = self.is_name("file") && *self.peek(1) == Tok::Punct(".");
        if file {
            self.bump();
            self.bump();
        }
        let (name, _) = self.name()?;
        let span = ByteRange::new(start, self.last_end());
        let r = FieldRef {
            note,
            file,
            this,
            name,
            span,
        };
        Ok(Expr::new(ExprKind::Ref(r), span))
    }
}

fn one_or(mut of: Vec<Source>, join: fn(Vec<Source>) -> Source) -> Source {
    match of.pop() {
        Some(only) if of.is_empty() => only,
        last => {
            of.extend(last);
            join(of)
        }
    }
}
