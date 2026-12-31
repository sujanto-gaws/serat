//! The typechecker. It turns expressions into the typed tree of [`crate::ir`] and
//! the `from` clause into its condition, choosing every value column from the kinds
//! the schema declares (lowering.md §3, §4). Errors are collected; a node that was
//! refused is [`Ty::Error`] and is not complained about twice.

use std::collections::BTreeSet;

use serat_core::{ByteRange, FieldSpec, ScalarKind, fold_case};

use crate::Context;
use crate::ast::{Expr, ExprKind, FieldRef, Rollup, Source, Target};
use crate::diag::{Code, Diagnostic};
use crate::emit::{self, Mode};
use crate::ir::{FieldUse, Kind, Node, T, Ty};
use crate::limits;
use serat_core::query::{ColumnKind, Deps, Param, RollupPlan, SourceKind, SourceRows};

/// The rows an expression is read over: the query's own, or a rollup's linked rows.
#[derive(Debug)]
pub(crate) struct Scope {
    /// Rows are tasks.
    pub tasks: bool,
    /// Alias of the note, of its asset and of the task.
    pub note: &'static str,
    pub asset: &'static str,
    pub task: &'static str,
    /// Prefix of the pivot aliases.
    pub prefix: String,
    /// The types the rows can have; `None` on an untyped source.
    pub types: Option<BTreeSet<String>>,
    /// Column expressions, and the pivot each one needs.
    pub cols: Vec<(String, Option<usize>)>,
    /// The columns the emitted text names; only these are selected and joined.
    pub used: BTreeSet<usize>,
    /// Keys of the pivot joins, as their bound parameters.
    pub pivots: Vec<String>,
}

impl Scope {
    fn new(tasks: bool, linked: bool, prefix: String) -> Self {
        let (note, asset, task) = if linked {
            ("t", "ta", "tk")
        } else {
            ("n", "a", "k")
        };
        Self {
            tasks,
            note,
            asset,
            task,
            prefix,
            types: None,
            cols: Vec::new(),
            used: BTreeSet::new(),
            pivots: Vec::new(),
        }
    }

    pub(crate) fn column(&mut self, sql: String, pivot: Option<usize>) -> usize {
        if let Some(at) = self.cols.iter().position(|(have, _)| *have == sql) {
            return at;
        }
        self.cols.push((sql, pivot));
        self.cols.len() - 1
    }

    /// The joins the used columns of the pivots `of` need, onto the note whose id is
    /// `id`, and how many.
    pub(crate) fn joins(&self, id: &str, of: impl Fn(usize) -> bool) -> (String, usize) {
        let needed: BTreeSet<usize> = self
            .used
            .iter()
            .filter_map(|&c| self.cols[c].1)
            .filter(|&p| of(p))
            .collect();
        let mut sql = String::new();
        for &at in &needed {
            let (alias, key) = (self.alias(at), &self.pivots[at]);
            sql.push_str(&format!(
                " LEFT JOIN fields {alias} ON {alias}.note_id = {id} AND {alias}.key = {key} \
                 AND {alias}.id = (SELECT min(x.id) FROM fields x WHERE x.note_id = {id} \
                 AND x.key = {key} AND x.on_task = 0)"
            ));
        }
        (sql, needed.len())
    }

    pub(crate) fn alias(&self, pivot: usize) -> String {
        format!("{}{}", self.prefix, pivot + 1)
    }
}

/// What is visible where an expression stands.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cx {
    /// Lets defined above; `None` inside a rollup, which reads the linked row.
    pub lets: Option<usize>,
    /// `count()` and the like are allowed: `select` or `sort` after `group by`.
    pub aggregates: bool,
}

#[derive(Debug)]
pub(crate) struct Let {
    pub value: T,
    /// Index into the rollup plans.
    pub rollup: Option<usize>,
    /// Its share of the plan's probes and tables, counted only if a clause reads it.
    pub probes: usize,
    pub tables: BTreeSet<&'static str>,
}

pub(crate) struct Checker<'a> {
    pub ctx: &'a Context<'a>,
    pub text: &'a str,
    pub params: Vec<(String, Param)>,
    pub errors: Vec<Diagnostic>,
    pub warnings: Vec<Diagnostic>,
    pub deps: Deps,
    pub scope: Scope,
    /// Every let name of the query, in order.
    pub let_names: Vec<String>,
    pub lets: Vec<Let>,
    pub rollups: Vec<RollupPlan>,
    /// For each rollup, what the grouped pass is written from.
    pub grouped: Vec<Grouped>,
    pub probes: usize,
    pub tables: BTreeSet<&'static str>,
    /// Lower without ADR-0022 Amendments 2 and 3, for the differential tests.
    pub general: bool,
    /// Where to point if a consulted type turns out to be stale.
    stale_at: Vec<(Option<String>, ByteRange)>,
}

const NOTE_ATTRIBUTES: [&str; 2] = ["title", "type"];
const TASK_ATTRIBUTES: [&str; 7] = ["text", "status", "done", "marker", "due", "owner", "est"];

fn kind_of(kind: ScalarKind) -> Kind {
    match kind {
        ScalarKind::Text => Kind::Text,
        ScalarKind::Number => Kind::Num,
        ScalarKind::Date => Kind::Date,
        ScalarKind::Boolean => Kind::Bool,
    }
}

fn value_column(kind: Kind) -> &'static str {
    match kind {
        Kind::Text => "val_text",
        Kind::Num => "val_num",
        Kind::Date => "val_date",
        Kind::Bool => "val_bool",
    }
}

pub(crate) fn column_kind(ty: Ty) -> ColumnKind {
    match ty {
        Ty::Known(Kind::Text) => ColumnKind::Text,
        Ty::Known(Kind::Num) => ColumnKind::Num,
        Ty::Known(Kind::Date) => ColumnKind::Date,
        Ty::Known(Kind::Bool) => ColumnKind::Bool,
        Ty::List(_) => ColumnKind::List,
        Ty::Open | Ty::Error => ColumnKind::Any,
    }
}

/// One rollup as the grouped pass reads it (ADR-0022 Amendment 3). The fragments are
/// those of the correlated form, over `t`, `ta`, `tk` and the field joins.
#[derive(Debug, Default)]
pub(crate) struct Grouped {
    /// `total`, `count`, `avg`, `min` or `max`.
    pub function: String,
    /// The field; `None` for a count that names none.
    pub value: Option<String>,
    /// The filter's conjuncts that read no joined field: of the note, the asset or
    /// the task, or by a subquery of their own. They narrow `nv` before the joins.
    pub narrow: Vec<String>,
    /// The conjuncts that read a joined field, tested after the neighbours are read.
    pub keep: Vec<String>,
    /// The value's own field onto `t.id`, by `CROSS JOIN`: a neighbour without it is
    /// dropped before anything else is read (ADR-0022 Amendment 4 decision 5). Empty if
    /// the value reads no field.
    pub value_join: String,
    /// The joins of pass 3 onto `t.id` for every other field.
    pub joins: String,
}

/// `rollup(in, count)` over `links` alone: `{0}` is the row, `{1}` its asset or NULL.
const LINKS_IN: &str = "(SELECT count(DISTINCT l.src_note) FROM links l \
     WHERE l.dst_note IN ({0}, {1}) AND l.src_note <> {0})";

/// `rollup(out, count)` over `links` alone. A linked asset stands as its sidecar, read
/// from the CTE `sd` of [`SIDECARS`]; an unresolved link and a tag have no `dst_note`.
const LINKS_OUT: &str = "(SELECT count(DISTINCT coalesce((SELECT sd.sidecar FROM sd \
     WHERE sd.asset = l.dst_note), l.dst_note)) FROM links l WHERE l.src_note = {0} \
     AND l.dst_note IS NOT NULL AND coalesce((SELECT sd.sidecar FROM sd \
     WHERE sd.asset = l.dst_note), l.dst_note) <> {0})";

/// The assets that have a sidecar, for [`LINKS_OUT`].
pub(crate) const SIDECARS: &str = "sd AS MATERIALIZED (SELECT d.id AS asset, sc.id AS sidecar \
     FROM notes d JOIN notes sc ON sc.path = d.sidecar_path WHERE d.sidecar_path IS NOT NULL)";

/// `dst` is the row for `id`, or the sidecar of the asset it is.
fn target_ids(id: &str) -> String {
    format!(
        "SELECT id FROM notes WHERE id = {id} UNION SELECT sc.id FROM notes t0 \
         JOIN notes sc ON sc.path = t0.sidecar_path WHERE t0.id = {id}"
    )
}

impl<'a> Checker<'a> {
    pub(crate) fn new(ctx: &'a Context<'a>, text: &'a str, tasks: bool) -> Self {
        Self {
            ctx,
            text,
            params: Vec::new(),
            errors: Vec::new(),
            warnings: Vec::new(),
            deps: Deps::default(),
            scope: Scope::new(tasks, false, "f".to_owned()),
            let_names: Vec::new(),
            lets: Vec::new(),
            rollups: Vec::new(),
            grouped: Vec::new(),
            probes: 0,
            tables: BTreeSet::new(),
            general: false,
            stale_at: Vec::new(),
        }
    }

    pub(crate) fn error(&mut self, code: Code, span: ByteRange, message: impl Into<String>) -> T {
        self.errors.push(Diagnostic::new(code, span, message));
        T::invalid(span)
    }

    fn mismatch(&mut self, t: &T, message: &str) -> T {
        if t.ty == Ty::Error {
            return T::invalid(t.span);
        }
        self.error(Code::KindMismatch, t.span, message)
    }

    // ----- parameters -----

    fn param(&mut self, value: Param) -> String {
        let fixed = |name: &str| name.starts_with(":p") || name.starts_with(":link");
        let same = |have: &Param| match (have, &value) {
            (Param::Link { target: a, .. }, Param::Link { target: b, .. }) => a == b,
            (a, b) => a == b,
        };
        if let Some((name, _)) = self
            .params
            .iter()
            .find(|(name, have)| fixed(name) && same(have))
        {
            return name.clone();
        }
        let prefix = if matches!(value, Param::Link { .. }) {
            ":link"
        } else {
            ":p"
        };
        let n = self
            .params
            .iter()
            .filter(|(name, _)| name.trim_end_matches(|c: char| c.is_ascii_digit()) == prefix)
            .count();
        let name = format!("{prefix}{}", n + 1);
        self.params.push((name.clone(), value));
        name
    }

    pub(crate) fn named(&mut self, name: &str, value: Param) -> String {
        if !self.params.iter().any(|(have, _)| have == name) {
            self.params.push((name.to_owned(), value));
        }
        name.to_owned()
    }

    fn string(&mut self, value: &str) -> String {
        self.param(Param::Text(value.to_owned()))
    }

    fn this(&mut self, span: ByteRange) -> String {
        match self.ctx.this_note {
            Some(id) => self.named(":this", Param::Int(id)),
            None => {
                self.error(Code::NoThis, span, "no note holds this query");
                "NULL".to_owned()
            }
        }
    }

    // ----- types -----

    fn consult(&mut self, name: &str, span: ByteRange) {
        let hash = self.ctx.schema.spec_hash(name).map(str::to_owned);
        if !self.deps.types.iter().any(|(have, _)| have == name) {
            self.deps.types.push((name.to_owned(), hash));
            self.stale_at.push((Some(name.to_owned()), span));
        }
    }

    /// Refuse a query that consulted a type still being re-coerced.
    pub(crate) fn finish_deps(&mut self) {
        if self.deps.every_type {
            let at = self
                .stale_at
                .iter()
                .find(|(name, _)| name.is_none())
                .map_or(ByteRange::new(0, 4), |(_, span)| *span);
            let names: Vec<String> = self
                .ctx
                .schema
                .type_specs()
                .iter()
                .map(|spec| spec.name.clone())
                .collect();
            for name in names {
                self.consult(&name, at);
            }
        }
        let stale = self.ctx.stale;
        let found = self.stale_at.iter().find_map(|(name, span)| match name {
            Some(name) => stale.contains(name).then(|| (name.clone(), *span)),
            None => stale.first().map(|first| (first.clone(), *span)),
        });
        if let Some((name, span)) = found {
            self.error(
                Code::TypesUpdating,
                span,
                format!("type `{name}` is being updated; try again"),
            );
        }
        self.deps.types.sort();
    }

    /// Every declaration of `key` among the scope's types.
    fn declarations(&self, key: &str, types: Option<&BTreeSet<String>>) -> Vec<&'a FieldSpec> {
        let schema = self.ctx.schema;
        match types {
            Some(types) => types
                .iter()
                .filter_map(|name| schema.type_spec(name)?.field(key))
                .collect(),
            None => schema
                .type_specs()
                .into_iter()
                .filter_map(|spec| spec.field(key))
                .collect(),
        }
    }

    /// A field of the row (or of `this`), as written at `span`.
    fn field(&mut self, key: &str, span: ByteRange, this: bool) -> T {
        let types = if this { None } else { self.scope.types.clone() };
        let found = self.declarations(key, types.as_ref());
        let one = found
            .first()
            .filter(|first| {
                found
                    .iter()
                    .all(|f| (f.kind, f.list) == (first.kind, first.list))
            })
            .map(|first| (kind_of(first.kind), first.list));
        // An enumeration stands only if every declaration has one.
        let values = one.and_then(|_| {
            found
                .iter()
                .map(|f| f.values.clone())
                .collect::<Option<Vec<_>>>()
                .map(|all| all.concat())
        });
        let kind = one.map(|(kind, list)| {
            column_kind(if list {
                Ty::List(kind)
            } else {
                Ty::Known(kind)
            })
        });
        if let Some(types) = &types {
            for name in types {
                self.consult(name, span);
            }
        } else {
            self.deps.every_type = true;
            self.stale_at.push((None, span));
            if !self.deps.fields.iter().any(|(have, _)| have == key) {
                self.deps.fields.push((key.to_owned(), kind));
            }
        }
        let written = &self.text[span.start..span.end];
        if found.is_empty() {
            if types.is_some() {
                return self.error(
                    Code::UnknownField,
                    span,
                    format!("no field `{written}` on this type"),
                );
            }
            self.warnings.push(Diagnostic::new(
                Code::UndeclaredField,
                span,
                format!("no type declares `{written}`"),
            ));
        } else if one.is_none() {
            self.warnings.push(Diagnostic::new(
                Code::KindConflict,
                span,
                format!("`{written}` is declared with several kinds"),
            ));
        }
        let param = self.string(key);
        let used = FieldUse {
            key: key.to_owned(),
            param: param.clone(),
            list: one.is_some_and(|(_, list)| list),
            this,
            values,
        };
        let mut t = match one {
            None => T::new(
                Node::Open {
                    key: key.to_owned(),
                    this,
                },
                Ty::Open,
                span,
            ),
            Some((kind, false)) => {
                let node = self.value(&param, kind, this, span);
                T::new(node, Ty::Known(kind), span)
            }
            Some((kind, true)) => {
                if this {
                    return self.error(
                        Code::KindMismatch,
                        span,
                        "`this.` reads scalar fields only",
                    );
                }
                let id = self.note_id(span);
                let column = value_column(kind);
                self.tables.insert("fields");
                let sql = format!(
                    "(SELECT nullif(json_group_array(v), '[]') FROM (SELECT x.{column} AS v \
                     FROM fields x WHERE x.note_id = {{0}} AND x.key = {param} \
                     AND x.on_task = 0 ORDER BY x.id))"
                );
                T::new(Node::Call(sql, vec![id]), Ty::List(kind), span)
            }
        };
        t.field = Some(used);
        t
    }

    /// The column of a scalar field that holds values of `kind`.
    fn value(&mut self, param: &str, kind: Kind, this: bool, span: ByteRange) -> Node {
        let column = value_column(kind);
        self.tables.insert("fields");
        if this {
            let id = self.this(span);
            let sql = format!(
                "(SELECT x.{column} FROM fields x WHERE x.note_id = {id} AND x.key = {param} \
                 AND x.on_task = 0 ORDER BY x.id LIMIT 1)"
            );
            return Node::Call(sql, Vec::new());
        }
        let at = self.pivot(param);
        let sql = format!("{}.{column}", self.scope.alias(at));
        Node::Col(self.scope.column(sql, Some(at)))
    }

    /// The pivot join of the key bound to `param`, once per row source (ADR-0003).
    fn pivot(&mut self, param: &str) -> usize {
        match self.scope.pivots.iter().position(|p| p == param) {
            Some(at) => at,
            None => {
                self.scope.pivots.push(param.to_owned());
                self.scope.pivots.len() - 1
            }
        }
    }

    /// Choose the column of an undeclared field. Anything else is left as it is.
    pub(crate) fn pick(&mut self, mut t: T, kind: Kind) -> T {
        if let Node::Open { key, this } = &t.node {
            let (key, this) = (key.clone(), *this);
            let param = self.string(&key);
            t.node = self.value(&param, kind, this, t.span);
            t.ty = Ty::Known(kind);
        }
        t
    }

    /// `t` as a value of `kind`, where nothing may choose an undeclared column.
    fn want(&mut self, t: T, kind: Kind) -> T {
        match t.ty {
            Ty::Known(have) if have == kind => t,
            Ty::Open => self.kind_needed(&t),
            _ => self.mismatch(&t, "wrong kind"),
        }
    }

    pub(crate) fn kind_needed(&mut self, t: &T) -> T {
        self.error(
            Code::KindNeeded,
            t.span,
            "say which kind: compare it, or use text(), number(), date() or boolean()",
        )
    }

    /// `t` as a condition or a Bool value: never unknown.
    pub(crate) fn condition(&mut self, t: T) -> T {
        let t = self.want(t, Kind::Bool);
        match t.node {
            Node::Compare(..)
            | Node::In(..)
            | Node::Chain(..)
            | Node::Not(_)
            | Node::Nullable(_)
            | Node::Invalid => t,
            _ => {
                let span = t.span;
                T::new(Node::Nullable(Box::new(t)), Ty::Known(Kind::Bool), span)
            }
        }
    }

    fn column(&mut self, sql: String, kind: Kind, span: ByteRange) -> T {
        let at = self.scope.column(sql, None);
        T::new(Node::Col(at), Ty::Known(kind), span)
    }

    pub(crate) fn note_id(&mut self, span: ByteRange) -> T {
        let sql = format!("{}.id", self.scope.note);
        self.column(sql, Kind::Num, span)
    }

    // ----- names -----

    fn task_attribute(&mut self, name: &str, span: ByteRange) -> T {
        let k = self.scope.task;
        let (sql, kind) = match name {
            "text" => (format!("{k}.text"), Kind::Text),
            "status" => (
                format!("CASE WHEN {k}.done = 1 THEN 'done' ELSE 'open' END"),
                Kind::Text,
            ),
            "done" => (format!("{k}.done"), Kind::Bool),
            "marker" => (format!("{k}.status"), Kind::Text),
            "due" => (format!("{k}.due"), Kind::Date),
            "owner" => (format!("{k}.owner"), Kind::Text),
            "est" => (format!("{k}.est"), Kind::Num),
            _ => {
                return self.error(
                    Code::UnknownField,
                    span,
                    format!("a task has no `{name}`; the note's own is `note.{name}`"),
                );
            }
        };
        self.column(sql, kind, span)
    }

    /// `title`, `type` or `file.<name>` of the scope's note; `None` if `name` is none.
    fn attribute(&mut self, file: bool, name: &str, span: ByteRange) -> Option<T> {
        let (n, a) = (self.scope.note, self.scope.asset);
        let path = format!("coalesce({a}.path, {n}.path)");
        let file_name = format!("coalesce({a}.file_name, {n}.file_name)");
        let (sql, kind) = match (file, name) {
            (false, "title") => (format!("coalesce({n}.title, {n}.file_name)"), Kind::Text),
            (false, "type") => (format!("{n}.type"), Kind::Text),
            (true, "path") => (path, Kind::Text),
            (true, "name") => (
                format!(
                    "CASE WHEN {file_name} LIKE '%.md' THEN substr({file_name}, 1, \
                     length({file_name}) - 3) ELSE {file_name} END"
                ),
                Kind::Text,
            ),
            (true, "folder") => (
                format!("rtrim(rtrim({path}, replace({path}, '/', '')), '/')"),
                Kind::Text,
            ),
            (true, "kind") => (
                format!(
                    "CASE WHEN {n}.kind = 'asset' OR {a}.id IS NOT NULL THEN 'asset' \
                     ELSE 'note' END"
                ),
                Kind::Text,
            ),
            (true, "size") => (format!("coalesce({a}.size, {n}.size)"), Kind::Num),
            (true, "words") => (format!("{n}.word_count"), Kind::Num),
            (true, "mday") => (
                format!("date(coalesce({a}.mtime, {n}.mtime) / 1000, 'unixepoch', 'localtime')"),
                Kind::Date,
            ),
            (true, "tags") => {
                let id = self.note_id(span);
                self.tables.extend(["fields", "links"]);
                let sql = "(SELECT json_group_array(v) FROM (SELECT v FROM \
                           (SELECT x.val_text AS v, 0 AS s, x.id AS o FROM fields x \
                           WHERE x.note_id = {0} AND x.key = 'tags' AND x.on_task = 0 \
                           UNION ALL SELECT l.dst_path, 1, l.id FROM links l \
                           WHERE l.src_note = {0} AND l.kind = 'tag') \
                           GROUP BY v ORDER BY min(s), min(o)))";
                let mut t = T::new(
                    Node::Call(sql.to_owned(), vec![id]),
                    Ty::List(Kind::Text),
                    span,
                );
                t.field = Some(FieldUse {
                    key: "file.tags".to_owned(),
                    param: String::new(),
                    list: true,
                    this: false,
                    values: None,
                });
                return Some(t);
            }
            _ => return None,
        };
        Some(self.column(sql, kind, span))
    }

    pub(crate) fn reference(&mut self, r: &FieldRef, cx: Cx) -> T {
        let (name, span) = (r.name.as_str(), r.span);
        if r.this {
            return match (r.file, name) {
                (false, "title") => {
                    let id = self.this(span);
                    let sql =
                        format!("(SELECT coalesce(title, file_name) FROM notes WHERE id = {id})");
                    T::new(Node::Call(sql, Vec::new()), Ty::Known(Kind::Text), span)
                }
                (true, "path") => {
                    let id = self.this(span);
                    let sql = format!("(SELECT path FROM notes WHERE id = {id})");
                    T::new(Node::Call(sql, Vec::new()), Ty::Known(Kind::Text), span)
                }
                (true, _) | (false, "type") => {
                    self.error(Code::UnknownField, span, "`this.` does not have it")
                }
                (false, key) => {
                    if self.ctx.this_note.is_none() {
                        // Before the lookup, so that the one error is about `this`.
                        let at = ByteRange::new(span.start, span.start + "this".len());
                        return self.error(Code::NoThis, at, "no note holds this query");
                    }
                    self.field(key, span, true)
                }
            };
        }
        if !r.note
            && !r.file
            && let Some(visible) = cx.lets
            && let Some(at) = self.let_names.iter().position(|n| n == name)
        {
            if at >= visible || at >= self.lets.len() {
                return self.error(
                    Code::LetBeforeDefinition,
                    span,
                    format!("`{name}` is defined below"),
                );
            }
            let ty = self.lets[at].value.ty;
            return T::new(Node::Let(at), ty, span);
        }
        if self.scope.tasks && !r.note {
            if r.file {
                return self.error(Code::UnknownField, span, "a task has no file attributes");
            }
            return self.task_attribute(name, span);
        }
        if r.note && !self.scope.tasks {
            return self.error(Code::UnknownField, span, "`note.` is for `from tasks`");
        }
        if let Some(t) = self.attribute(r.file, name, span) {
            return t;
        }
        if r.file {
            return self.error(Code::UnknownField, span, "no such file attribute");
        }
        self.field(name, span, false)
    }

    /// Whether a let may not be called `name`.
    pub(crate) fn name_in_use(&self, name: &str) -> bool {
        NOTE_ATTRIBUTES.contains(&name)
            || (self.scope.tasks && TASK_ATTRIBUTES.contains(&name))
            || !self
                .declarations(name, self.scope.types.as_ref())
                .is_empty()
    }

    // ----- expressions -----

    pub(crate) fn expr(&mut self, e: &Expr, cx: Cx) -> T {
        let span = e.span;
        let lit = |name: String, kind: Kind| T::new(Node::Lit(name), Ty::Known(kind), span);
        match &e.kind {
            ExprKind::Str(s) => lit(self.string(s), Kind::Text),
            ExprKind::Num(n) => lit(self.param(Param::Num(*n)), Kind::Num),
            ExprKind::Date(d) => lit(self.string(d), Kind::Date),
            ExprKind::Bool(b) => lit(self.param(Param::Int(i64::from(*b))), Kind::Bool),
            ExprKind::Tag(_) | ExprKind::Link(_) | ExprKind::This | ExprKind::Duration(..) => {
                self.error(Code::SyntaxError, span, "a value is expected here")
            }
            ExprKind::Ref(r) => self.reference(r, cx),
            ExprKind::Call {
                name,
                name_span,
                args,
            } => self.call(name, *name_span, args, span, cx),
            ExprKind::Or(of) => self.chain(" OR ", of, span, cx),
            ExprKind::And(of) => self.chain(" AND ", of, span, cx),
            ExprKind::Not(inner) => {
                let t = self.expr(inner, cx);
                // The partial index on open tasks needs the literal `done = 0`.
                if let Some(done) = self.done_column(&t) {
                    return T::new(
                        Node::Call("({0} = 0)".to_owned(), vec![done]),
                        Ty::Known(Kind::Bool),
                        span,
                    );
                }
                let t = self.condition(t);
                T::new(Node::Not(Box::new(t)), Ty::Known(Kind::Bool), span)
            }
            ExprKind::Compare(a, op, b) => self.compare(a, op, b, span, cx),
            ExprKind::Has(a, b) => self.has(a, b, span, cx),
            ExprKind::In(a, list) => self.within(a, list, span, cx),
            ExprKind::Sum(first, rest) => {
                let mut acc = self.expr(first, cx);
                for (op, term) in rest {
                    acc = self.add(acc, op, term, cx);
                }
                acc.span = span;
                acc
            }
            ExprKind::Product(first, rest) => {
                let t = self.expr(first, cx);
                let mut acc = self.want(t, Kind::Num);
                for (op, term) in rest {
                    let t = self.expr(term, cx);
                    let t = self.want(t, Kind::Num);
                    let sql = if *op == "/" {
                        "(CAST({0} AS REAL) / {1})"
                    } else {
                        "({0} * {1})"
                    };
                    acc = binary(sql, acc, t, Kind::Num, span);
                }
                acc
            }
            ExprKind::Neg(inner) => {
                let t = self.expr(inner, cx);
                let t = self.want(t, Kind::Num);
                if t.ty == Ty::Error {
                    return t;
                }
                T::new(
                    Node::Call("(- {0})".to_owned(), vec![t]),
                    Ty::Known(Kind::Num),
                    span,
                )
            }
        }
    }

    fn chain(&mut self, op: &'static str, of: &[Expr], span: ByteRange, cx: Cx) -> T {
        let of = of
            .iter()
            .map(|e| {
                let t = self.expr(e, cx);
                self.condition(t)
            })
            .collect();
        T::new(Node::Chain(op, of), Ty::Known(Kind::Bool), span)
    }

    /// The `done` column, if `t` is the task attribute `done` itself.
    fn done_column(&self, t: &T) -> Option<T> {
        let Node::Col(at) = t.node else { return None };
        (self.scope.cols[at].0 == format!("{}.done", self.scope.task)).then(|| t.clone())
    }

    fn is_status(&self, t: &T) -> bool {
        let Node::Col(at) = t.node else { return false };
        self.scope.cols[at].0.starts_with("CASE WHEN")
            && self.scope.cols[at].0.ends_with("'open' END")
    }

    /// A task `status` is open or done, nothing else.
    fn check_status(&mut self, value: &Expr) -> bool {
        match &value.kind {
            ExprKind::Str(s) if s != "open" && s != "done" => {
                self.error(Code::UnknownValue, value.span, "a task is `open` or `done`");
                false
            }
            _ => true,
        }
    }

    fn check_values(&mut self, field: &T, value: &Expr) {
        if let (Some(used), ExprKind::Str(s)) = (&field.field, &value.kind)
            && let Some(values) = &used.values
            && !values.contains(s)
        {
            self.warnings.push(Diagnostic::new(
                Code::UnknownValue,
                value.span,
                "not one of the field's values",
            ));
        }
    }

    fn compare(&mut self, a: &Expr, op: &'static str, b: &Expr, span: ByteRange, cx: Cx) -> T {
        let mut left = self.expr(a, cx);
        let mut right = self.expr(b, cx);
        let status = if self.is_status(&left) {
            Some(b)
        } else if self.is_status(&right) {
            Some(a)
        } else {
            None
        };
        if let Some(value) = status {
            if !self.check_status(value) {
                return T::invalid(span);
            }
            if let (ExprKind::Str(s), "=" | "!=") = (&value.kind, op) {
                let done = (s == "done") == (op == "=");
                let k = self.scope.task;
                let column = self.column(format!("{k}.done"), Kind::Bool, span);
                let sql = if done { "({0} = 1)" } else { "({0} = 0)" };
                return T::new(
                    Node::Call(sql.to_owned(), vec![column]),
                    Ty::Known(Kind::Bool),
                    span,
                );
            }
        }
        if let (Some(done), ExprKind::Bool(value), "=" | "!=") =
            (self.done_column(&left), &b.kind, op)
        {
            let sql = if *value == (op == "=") {
                "({0} = 1)"
            } else {
                "({0} = 0)"
            };
            return T::new(
                Node::Call(sql.to_owned(), vec![done]),
                Ty::Known(Kind::Bool),
                span,
            );
        }
        match (left.ty, right.ty) {
            (Ty::Error, _) | (_, Ty::Error) => return T::invalid(span),
            (Ty::List(_), _) => return self.mismatch(&left, "a list is tested with `has`"),
            (_, Ty::List(_)) => return self.mismatch(&right, "a list is tested with `has`"),
            (Ty::Open, Ty::Open) => return self.kind_needed(&left),
            (Ty::Open, Ty::Known(kind)) => left = self.pick(left, kind),
            (Ty::Known(kind), Ty::Open) => right = self.pick(right, kind),
            (Ty::Known(x), Ty::Known(y)) if x != y => {
                return self.mismatch(&right, "the two sides have different kinds");
            }
            (Ty::Known(_), Ty::Known(_)) => {}
        }
        if matches!(op, "=" | "!=") {
            self.check_values(&left, b);
            self.check_values(&right, a);
        }
        T::new(
            Node::Compare(op, Box::new(left), Box::new(right)),
            Ty::Known(Kind::Bool),
            span,
        )
    }

    fn within(&mut self, a: &Expr, list: &[Expr], span: ByteRange, cx: Cx) -> T {
        if list.len() > limits::OPERANDS {
            return self.error(Code::TooLarge, span, "too many values");
        }
        let mut left = self.expr(a, cx);
        let values: Vec<T> = list.iter().map(|e| self.expr(e, cx)).collect();
        if left.ty == Ty::Open
            && let Some(Ty::Known(kind)) = values.first().map(|v| v.ty)
        {
            left = self.pick(left, kind);
        }
        let kind = match left.ty {
            Ty::Known(kind) => kind,
            Ty::Error => return T::invalid(span),
            _ => return self.mismatch(&left, "`in` tests a single value"),
        };
        if let Some(odd) = values.iter().find(|v| v.ty != Ty::Known(kind)) {
            return self.mismatch(odd, "the value has another kind");
        }
        let status = self.is_status(&left);
        for value in list {
            if status && !self.check_status(value) {
                return T::invalid(span);
            }
            self.check_values(&left, value);
        }
        T::new(
            Node::In(Box::new(left), values),
            Ty::Known(Kind::Bool),
            span,
        )
    }

    fn has(&mut self, a: &Expr, b: &Expr, span: ByteRange, cx: Cx) -> T {
        let left = self.expr(a, cx);
        if left.ty == Ty::Error {
            return T::invalid(span);
        }
        let used = left
            .field
            .clone()
            .filter(|used| !used.this && (used.list || left.ty == Ty::Open));
        let Some(used) = used else {
            return self.mismatch(&left, "`has` tests a list");
        };
        if used.key == "file.tags" {
            let (ExprKind::Tag(tag) | ExprKind::Str(tag)) = &b.kind else {
                let t = self.expr(b, cx);
                return self.mismatch(&t, "a tag or a string");
            };
            let tag = tag.clone();
            let id = self.note_id(span);
            let sql = self.tagged(&[tag.as_str()], "{0}");
            return T::new(Node::Call(sql, vec![id]), Ty::Known(Kind::Bool), span);
        }
        let value = self.expr(b, cx);
        let kind = match (left.ty, value.ty) {
            (_, Ty::Error) => return T::invalid(span),
            (Ty::Open, Ty::Known(kind)) => kind,
            (Ty::List(x), Ty::Known(y)) if x == y => x,
            _ => return self.mismatch(&value, "the value has another kind"),
        };
        self.check_values(&left, b);
        let id = self.note_id(span);
        let (column, key) = (value_column(kind), used.param);
        self.probes += 1;
        self.tables.insert("fields");
        let sql = format!(
            "EXISTS (SELECT 1 FROM fields x WHERE x.note_id = {{0}} AND x.key = {key} \
             AND x.{column} = {{1}} AND x.on_task = 0)"
        );
        T::new(
            Node::Call(sql, vec![id, value]),
            Ty::Known(Kind::Bool),
            span,
        )
    }

    /// The row `id` carries one of the tags or a subtag of it, in the body or in its
    /// own `tags` field. `0` is the character after `/`.
    fn tagged(&mut self, tags: &[&str], id: &str) -> String {
        // The estimate keeps two probes for each tag: an upper bound.
        self.probes += 2 * tags.len();
        self.tables.extend(["fields", "links"]);
        let range = |this: &mut Self, column: &str, tag: String| {
            let exact = this.string(&tag);
            let from = this.string(&format!("{tag}/"));
            let to = this.string(&format!("{tag}0"));
            format!("({column} = {exact} OR ({column} >= {from} AND {column} < {to}))")
        };
        let (mut body, mut front) = (Vec::new(), Vec::new());
        for tag in tags {
            body.push(range(self, "l.dst_fold", fold_case(tag)));
            // `NOCASE` folds ASCII letters only, as the parameter does.
            let column = "x.val_text COLLATE NOCASE";
            front.push(range(self, column, tag.to_ascii_lowercase()));
        }
        let any = |of: Vec<String>| match of.as_slice() {
            [one] => one.clone(),
            _ => format!("({})", of.join(" OR ")),
        };
        let (body, front) = (any(body), any(front));
        format!(
            "(EXISTS (SELECT 1 FROM links l WHERE l.src_note = {id} AND l.kind = 'tag' AND {body}) \
             OR EXISTS (SELECT 1 FROM fields x WHERE x.note_id = {id} AND x.key = 'tags' \
             AND x.on_task = 0 AND {front}))"
        )
    }

    fn add(&mut self, acc: T, op: &str, term: &Expr, cx: Cx) -> T {
        let span = ByteRange::new(acc.span.start, term.span.end);
        if acc.ty == Ty::Open {
            return self.kind_needed(&acc);
        }
        if let ExprKind::Duration(n, unit) = term.kind {
            if acc.ty != Ty::Known(Kind::Date) {
                if acc.ty == Ty::Error {
                    return T::invalid(span);
                }
                return self.error(
                    Code::KindMismatch,
                    term.span,
                    "a duration is added to a date",
                );
            }
            let (n, name, floor) = match unit {
                "d" => (u64::from(n), "day", ""),
                "w" => (u64::from(n) * 7, "day", ""),
                "mo" => (u64::from(n), "month", ", 'floor'"),
                _ => (u64::from(n), "year", ", 'floor'"),
            };
            let modifier = self.string(&format!("{op}{n} {name}"));
            let sql = format!("date({{0}}, {modifier}{floor})");
            return T::new(Node::Call(sql, vec![acc]), Ty::Known(Kind::Date), span);
        }
        let t = self.expr(term, cx);
        match (acc.ty, t.ty) {
            (Ty::Error, _) | (_, Ty::Error) => T::invalid(span),
            (_, Ty::Open) => self.kind_needed(&t),
            (Ty::Known(Kind::Num), Ty::Known(Kind::Num)) => {
                let sql = if op == "-" {
                    "({0} - {1})"
                } else {
                    "({0} + {1})"
                };
                binary(sql, acc, t, Kind::Num, span)
            }
            (Ty::Known(Kind::Date), Ty::Known(Kind::Date)) if op == "-" => binary(
                "(julianday(date({0})) - julianday(date({1})))",
                acc,
                t,
                Kind::Num,
                span,
            ),
            (Ty::Known(Kind::Num | Kind::Date), _) => self.mismatch(&t, "cannot be added"),
            _ => self.mismatch(&acc, "only numbers and dates are added"),
        }
    }

    fn call(
        &mut self,
        name: &str,
        name_span: ByteRange,
        args: &[Expr],
        span: ByteRange,
        cx: Cx,
    ) -> T {
        let arity = match name {
            "today" => (0, 0),
            "week_start" | "month_start" | "year_start" | "year" | "month" | "day" | "weekday"
            | "lower" | "upper" | "length" | "round" | "abs" | "exists" | "len" | "text"
            | "number" | "date" | "boolean" | "sum" | "avg" | "min" | "max" => (1, 1),
            "contains" | "starts_with" | "ends_with" | "links_to" => (2, 2),
            "if" => (3, 3),
            "concat" | "coalesce" => (2, limits::OPERANDS),
            "count" => (0, 1),
            _ => {
                return self.error(
                    Code::UnknownFunction,
                    name_span,
                    format!("there is no function `{name}`"),
                );
            }
        };
        if args.len() < arity.0 || args.len() > arity.1 {
            let code = if args.len() > limits::OPERANDS {
                Code::TooLarge
            } else {
                Code::WrongArity
            };
            return self.error(code, name_span, "wrong number of arguments");
        }
        let aggregate = matches!(name, "count" | "sum" | "avg" | "min" | "max");
        if aggregate && !cx.aggregates {
            return self.error(
                Code::NotGrouped,
                name_span,
                "an aggregate needs `group by`, and stands in `select` or `sort`",
            );
        }
        let inner = Cx {
            aggregates: cx.aggregates && !aggregate,
            ..cx
        };
        if name == "links_to" {
            return self.links_to(&args[0], &args[1], span, inner);
        }
        let mut t: Vec<T> = args.iter().map(|a| self.expr(a, inner)).collect();
        if t.iter().any(|t| t.ty == Ty::Error) {
            return T::invalid(span);
        }
        let done = |sql: &str, t: Vec<T>, kind: Kind| {
            T::new(Node::Call(sql.to_owned(), t), Ty::Known(kind), span)
        };
        match name {
            "today" => {
                let today = self.ctx.today.to_owned();
                let param = self.named(":today", Param::Text(today));
                T::new(Node::Lit(param), Ty::Known(Kind::Date), span)
            }
            "week_start" | "month_start" | "year_start" | "year" | "month" | "day" | "weekday" => {
                let arg = self.want(t.remove(0), Kind::Date);
                let (sql, kind) = match name {
                    "week_start" => ("date({0}, '-6 days', 'weekday 1')", Kind::Date),
                    "month_start" => ("date({0}, 'start of month')", Kind::Date),
                    "year_start" => ("date({0}, 'start of year')", Kind::Date),
                    "year" => ("CAST(strftime('%Y', {0}) AS INTEGER)", Kind::Num),
                    "month" => ("CAST(strftime('%m', {0}) AS INTEGER)", Kind::Num),
                    "day" => ("CAST(strftime('%d', {0}) AS INTEGER)", Kind::Num),
                    _ => (
                        "((CAST(strftime('%w', {0}) AS INTEGER) + 6) % 7 + 1)",
                        Kind::Num,
                    ),
                };
                done(sql, vec![arg], kind)
            }
            "lower" | "upper" | "length" => {
                let arg = self.want(t.remove(0), Kind::Text);
                let kind = if name == "length" {
                    Kind::Num
                } else {
                    Kind::Text
                };
                done(&format!("{name}({{0}})"), vec![arg], kind)
            }
            "round" | "abs" => {
                let arg = self.want(t.remove(0), Kind::Num);
                done(&format!("{name}({{0}})"), vec![arg], Kind::Num)
            }
            "contains" | "starts_with" | "ends_with" => {
                let t: Vec<T> = t.into_iter().map(|a| self.want(a, Kind::Text)).collect();
                let sql = match name {
                    "contains" => "(instr(lower({0}), lower({1})) > 0)",
                    "starts_with" => "(substr(lower({0}), 1, length({1})) = lower({1}))",
                    _ => "(substr(lower({0}), length({0}) - length({1}) + 1) = lower({1}))",
                };
                let call = done(sql, t, Kind::Bool);
                T::new(Node::Nullable(Box::new(call)), Ty::Known(Kind::Bool), span)
            }
            "concat" => {
                let t: Vec<T> = t.into_iter().map(|a| self.want(a, Kind::Text)).collect();
                let parts: Vec<String> = (0..t.len())
                    .map(|i| format!("ifnull({{{i}}}, '')"))
                    .collect();
                done(&format!("({})", parts.join(" || ")), t, Kind::Text)
            }
            "coalesce" | "if" => {
                let first = usize::from(name == "if");
                if name == "if" {
                    let c = self.condition(t.remove(0));
                    t.insert(0, c);
                }
                let kind = match t[first].ty {
                    Ty::Known(kind) => kind,
                    Ty::Open => return self.kind_needed(&t[first]),
                    _ => return self.mismatch(&t[first], "a single value is needed"),
                };
                let mut out: Vec<T> = t.drain(..first).collect();
                for arg in t {
                    out.push(self.want(arg, kind));
                }
                let sql = if name == "if" {
                    "CASE WHEN {0} THEN {1} ELSE {2} END".to_owned()
                } else {
                    let parts: Vec<String> = (0..out.len()).map(|i| format!("{{{i}}}")).collect();
                    format!("coalesce({})", parts.join(", "))
                };
                done(&sql, out, kind)
            }
            "exists" | "len" | "text" | "number" | "date" | "boolean" => {
                self.on_field(name, t.remove(0), span)
            }
            "count" => {
                let arg = t.pop().map(|a| {
                    let a = self.pick(a, Kind::Text);
                    if matches!(a.ty, Ty::List(_)) {
                        self.mismatch(&a, "a single value is needed")
                    } else {
                        a
                    }
                });
                T::new(
                    Node::Agg("count", arg.map(Box::new)),
                    Ty::Known(Kind::Num),
                    span,
                )
            }
            _ => self.aggregate(name, t.remove(0), span),
        }
    }

    /// `sum`, `avg`, `min` and `max` over `arg`.
    fn aggregate(&mut self, name: &str, arg: T, span: ByteRange) -> T {
        let numeric = matches!(name, "sum" | "avg");
        let arg = if numeric {
            self.want(arg, Kind::Num)
        } else {
            match arg.ty {
                Ty::Known(_) | Ty::Error => arg,
                Ty::Open => self.kind_needed(&arg),
                Ty::List(_) => self.mismatch(&arg, "a single value is needed"),
            }
        };
        let ty = if numeric {
            Ty::Known(Kind::Num)
        } else {
            arg.ty
        };
        let function = match name {
            "sum" => "total",
            "avg" => "avg",
            "min" => "min",
            _ => "max",
        };
        T::new(Node::Agg(function, Some(Box::new(arg))), ty, span)
    }

    /// The functions that act on a field itself.
    fn on_field(&mut self, name: &str, arg: T, span: ByteRange) -> T {
        let Some(used) = arg.field.clone().filter(|u| u.key != "file.tags") else {
            return self.mismatch(&arg, "a field is needed");
        };
        let (key, through_this) = (used.param.clone(), used.this);
        if matches!(name, "exists" | "len") {
            let id = if through_this {
                let param = self.this(span);
                T::new(Node::Lit(param), Ty::Known(Kind::Num), span)
            } else {
                self.note_id(span)
            };
            self.probes += 1;
            self.tables.insert("fields");
            let from = format!(
                "FROM fields x WHERE x.note_id = {{0}} AND x.key = {key} AND x.on_task = 0"
            );
            let (sql, kind) = if name == "exists" {
                (format!("EXISTS (SELECT 1 {from})"), Kind::Bool)
            } else {
                (format!("(SELECT count(*) {from})"), Kind::Num)
            };
            return T::new(Node::Call(sql, vec![id]), Ty::Known(kind), span);
        }
        if used.list {
            return self.mismatch(&arg, "a list has no single value");
        }
        let kind = match name {
            "text" => Kind::Text,
            "number" => Kind::Num,
            "date" => Kind::Date,
            _ => Kind::Bool,
        };
        let node = self.value(&key, kind, through_this, span);
        T::new(node, Ty::Known(kind), span)
    }

    fn links_to(&mut self, field: &Expr, target: &Expr, span: ByteRange, cx: Cx) -> T {
        let arg = self.expr(field, cx);
        if arg.ty == Ty::Error {
            return T::invalid(span);
        }
        let Some(used) = arg
            .field
            .clone()
            .filter(|u| u.key != "file.tags" && !u.this)
        else {
            return self.mismatch(&arg, "a field of the row is needed");
        };
        let link = match &target.kind {
            ExprKind::Link(link) => Some(link.clone()),
            ExprKind::This => None,
            _ => {
                let t = self.expr(target, cx);
                return self.mismatch(&t, "`[[link]]` or `this` is needed");
            }
        };
        let id = self.target(&Target {
            link,
            span: target.span,
        });
        let row = self.note_id(span);
        self.probes += 1;
        self.tables.insert("links");
        let sql = format!(
            "EXISTS (SELECT 1 FROM links l WHERE l.src_note = {{0}} AND l.field_key = {} \
             AND l.dst_note IN ({}))",
            used.param,
            target_ids(&id)
        );
        T::new(Node::Call(sql, vec![row]), Ty::Known(Kind::Bool), span)
    }

    /// The parameter holding the id of `[[link]]` or `this`.
    fn target(&mut self, target: &Target) -> String {
        match &target.link {
            None => self.this(target.span),
            Some(link) => {
                let name = link.split(['|', '#']).next().unwrap_or_default().trim();
                self.param(Param::Link {
                    target: name.to_owned(),
                    span: target.span,
                })
            }
        }
    }

    // ----- from -----

    /// The condition of a source, over the aliases `n` and `a`; the indexes that can
    /// drive it; and the types its rows can have.
    pub(crate) fn source(&mut self, source: &Source, positive: bool) -> Sourced {
        let plain = |sql: String, kind: SourceKind, indexes: &[&'static str]| Sourced {
            sql,
            kind,
            rows: SourceRows::All,
            indexes: if positive {
                indexes.to_vec()
            } else {
                Vec::new()
            },
            types: None,
            type_span: None,
        };
        match source {
            Source::Type {
                name,
                name_span,
                span,
            } => {
                let declared = self.ctx.schema.type_spec(name).is_some();
                if !declared {
                    self.error(Code::UnknownType, *name_span, "no such type");
                }
                self.consult(name, *span);
                let param = self.string(name);
                // `IS` under `not`, so that untyped notes are not dropped.
                let op = if positive { "=" } else { "IS" };
                let mut out = plain(
                    format!("n.type {op} {param}"),
                    SourceKind::Type,
                    &["ix_notes_type"],
                );
                out.types = declared.then(|| BTreeSet::from([name.clone()]));
                out.type_span = Some(*span);
                // Under `not` the count would be of the notes left out.
                if positive {
                    out.rows = SourceRows::Type(name.clone());
                }
                out
            }
            Source::Tag(tag) => {
                let sql = self.tagged(&[tag.as_str()], "n.id");
                plain(sql, SourceKind::Tag, &[])
            }
            Source::Folder(folder) => {
                let folder = folder.trim_end_matches('/');
                if folder.is_empty() {
                    return plain("1".to_owned(), SourceKind::All, &[]);
                }
                let range = (format!("{folder}/"), format!("{folder}0"));
                let from = self.string(&range.0);
                let to = self.string(&range.1);
                let mut out = plain(
                    format!("(n.path >= {from} AND n.path < {to})"),
                    SourceKind::Folder,
                    &["notes(path)"],
                );
                if positive {
                    out.rows = SourceRows::Folder {
                        from: range.0,
                        to: range.1,
                    };
                }
                out
            }
            Source::Notes => plain("n.kind = 'note'".to_owned(), SourceKind::All, &[]),
            Source::Assets => plain(
                "(n.kind = 'asset' OR a.id IS NOT NULL)".to_owned(),
                SourceKind::All,
                &[],
            ),
            Source::Backlinks(target) => {
                let id = self.target(target);
                self.tables.insert("links");
                let mut out = plain(
                    format!(
                        "n.id IN (SELECT l.src_note FROM links l WHERE l.dst_note IN ({}))",
                        target_ids(&id)
                    ),
                    SourceKind::Link,
                    &["ix_links_dst"],
                );
                if positive {
                    out.rows = SourceRows::Backlinks(id);
                }
                out
            }
            Source::Outlinks(target) => {
                let id = self.target(target);
                self.tables.insert("links");
                let mut out = plain(
                    format!(
                        "n.id IN (SELECT coalesce(sc.id, d.id) FROM links l \
                         JOIN notes d ON d.id = l.dst_note \
                         LEFT JOIN notes sc ON sc.path = d.sidecar_path \
                         WHERE l.src_note IN ({}))",
                        target_ids(&id)
                    ),
                    SourceKind::Link,
                    &["ix_links_src"],
                );
                if positive {
                    out.rows = SourceRows::Outlinks(id);
                }
                out
            }
            Source::Not(inner) => {
                let inner = self.source(inner, !positive);
                plain(format!("NOT ({})", inner.sql), SourceKind::Mixed, &[])
            }
            Source::And(of) | Source::Or(of) => {
                let and = matches!(source, Source::And(_));
                let mut sql = Vec::new();
                let mut indexes = Vec::new();
                // An `or` is driven by indexes only if every side is.
                let mut every = true;
                let mut types: Option<BTreeSet<String>> = None;
                let mut type_span = None;
                let mut rows = Vec::new();
                // The tags of an `or` are looked for together, where the first stands.
                let mut tags = Vec::new();
                let mut tags_at = 0;
                // One tag alone keeps its place, and so its statement.
                let shared = !and
                    && !self.general
                    && of.iter().filter(|p| matches!(p, Source::Tag(_))).count() > 1;
                for (i, part) in of.iter().enumerate() {
                    let part = match part {
                        Source::Tag(tag) if shared => {
                            if tags.is_empty() {
                                tags_at = sql.len();
                            }
                            tags.push(tag.as_str());
                            plain(String::new(), SourceKind::Tag, &[])
                        }
                        _ => self.source(part, positive),
                    };
                    if !part.sql.is_empty() {
                        sql.push(part.sql);
                    }
                    rows.push(part.rows);
                    type_span = type_span.or(part.type_span);
                    every &= !part.indexes.is_empty();
                    for index in part.indexes {
                        if !indexes.contains(&index) {
                            indexes.push(index);
                        }
                    }
                    if and {
                        types = match (types, part.types) {
                            (Some(a), Some(b)) => {
                                let both: BTreeSet<String> = a.intersection(&b).cloned().collect();
                                if both.is_empty() {
                                    let at = part.type_span.unwrap_or(ByteRange::empty_at(0));
                                    self.error(
                                        Code::EmptySource,
                                        at,
                                        "no note has both of these types",
                                    );
                                    Some(a)
                                } else {
                                    Some(both)
                                }
                            }
                            (a, b) => a.or(b),
                        };
                    } else {
                        types = match (types, part.types) {
                            (Some(mut a), Some(b)) => {
                                a.extend(b);
                                Some(a)
                            }
                            (None, b) if i == 0 => b,
                            _ => None,
                        };
                    }
                }
                if !tags.is_empty() {
                    sql.insert(tags_at, self.tagged(&tags, "n.id"));
                }
                if !and && !every {
                    indexes.clear();
                }
                Sourced {
                    sql: format!("({})", sql.join(if and { " AND " } else { " OR " })),
                    kind: SourceKind::Mixed,
                    indexes,
                    types: types.filter(|_| positive),
                    type_span,
                    rows: match (positive, and) {
                        (false, _) => SourceRows::All,
                        (true, true) => SourceRows::And(rows),
                        (true, false) => SourceRows::Or(rows),
                    },
                }
            }
        }
    }

    // ----- rollups -----

    pub(crate) fn rollup(&mut self, r: &Rollup) -> T {
        if self.rollups.len() == limits::ROLLUPS {
            return self.error(Code::TooLarge, r.span, "too many rollups");
        }
        let mut scope = Scope::new(r.tasks, true, format!("r{}f", self.rollups.len() + 1));
        let typed = r.filter.as_ref().and_then(|f| type_filter(f, r.tasks));
        if let Some((name, span)) = typed {
            self.consult(name, span);
            if self.ctx.schema.type_spec(name).is_some() {
                scope.types = Some(BTreeSet::from([name.to_owned()]));
            }
        }
        let row = self.note_id(r.span);
        let asset = format!("{}.id", self.scope.asset);
        let asset = self.column(asset, Kind::Num, r.span);
        let outer = std::mem::replace(&mut self.scope, scope);
        let cx = Cx {
            lets: None,
            aggregates: false,
        };
        let filter = r.filter.as_ref().map(|f| {
            let t = self.expr(f, cx);
            self.condition(t)
        });
        let field = r.field.as_ref().map(|f| {
            let t = self.reference(f, cx);
            match (r.agg.as_str(), t.ty) {
                ("count", Ty::Open) => self.pick(t, Kind::Text),
                (_, Ty::Open) => self.kind_needed(&t),
                (_, Ty::List(_)) => self.mismatch(&t, "a single value is needed"),
                ("sum" | "avg", _) => self.want(t, Kind::Num),
                _ => t,
            }
        });
        let ty = match (r.agg.as_str(), &field) {
            ("min" | "max", Some(t)) => t.ty,
            _ => Ty::Known(Kind::Num),
        };
        let failed = filter.iter().chain(&field).any(|t| t.ty == Ty::Error);
        let sql = if failed {
            None
        } else {
            let mut emitter = emit::Emitter::new(&mut self.scope);
            let mut of_value = BTreeSet::new();
            if let Some(f) = &field {
                emit::fields_of(f, emitter.scope(), &mut of_value);
            }
            let value = field.map(|f| emitter.emit(&f, &mut Mode::Direct, false));
            let (mut narrow, mut keep) = (Vec::new(), Vec::new());
            for t in filter.iter().flat_map(conjuncts) {
                let mut joined = BTreeSet::new();
                emit::fields_of(t, emitter.scope(), &mut joined);
                let sql = emitter.emit(t, &mut Mode::Direct, true);
                if joined.is_empty() {
                    narrow.push(sql);
                } else {
                    keep.push(sql);
                }
            }
            let filter = filter.map(|f| emitter.emit(&f, &mut Mode::Direct, true));
            let overflow = emitter.overflow;
            let function = match r.agg.as_str() {
                "sum" => "total",
                other => other,
            };
            let note = format!("{}.id", self.scope.note);
            let (joins, pivots) = self.scope.joins(&note, |_| true);
            if pivots > limits::KEYS {
                self.error(Code::TooLarge, r.span, "too many fields");
            }
            if overflow {
                self.error(Code::TooLarge, r.span, "the query expands too far");
            }
            let neighbours = if r.out {
                "SELECT coalesce(sc.id, d.id) FROM links l JOIN notes d ON d.id = l.dst_note \
                 LEFT JOIN notes sc ON sc.path = d.sidecar_path WHERE l.src_note = {0}"
            } else {
                "SELECT l.src_note FROM links l WHERE l.dst_note IN ({0}, {1})"
            };
            let tasks = if r.tasks {
                self.tables.insert("tasks");
                " JOIN tasks tk ON tk.note_id = t.id"
            } else {
                ""
            };
            self.tables.extend(["notes", "links"]);
            // A count of the neighbours needs nothing of them: both ends of a link
            // are rows of `notes`, or `dst_note` is NULL (ADR-0022 Amendment 2).
            let links_only = !self.general
                && r.agg == "count"
                && r.field.is_none()
                && r.filter.is_none()
                && !r.tasks;
            let (value_join, _) = self.scope.joins(&note, |p| of_value.contains(&p));
            let value_join = value_join.replace(" LEFT JOIN ", " CROSS JOIN ");
            let (other_joins, _) = self.scope.joins(&note, |p| !of_value.contains(&p));
            self.rollups.push(RollupPlan {
                out: r.out,
                tasks: r.tasks,
                pivots,
                links_only,
                after_limit: false,
                grouped: false,
            });
            self.grouped.push(Grouped {
                function: function.to_owned(),
                value: value.clone(),
                narrow,
                keep,
                value_join,
                joins: other_joins,
            });
            let value = value.unwrap_or_else(|| "*".to_owned());
            let filter = filter.map_or_else(String::new, |f| format!(" AND {f}"));
            Some(match (links_only, r.out) {
                (true, false) => LINKS_IN.to_owned(),
                (true, true) => LINKS_OUT.to_owned(),
                (false, _) => format!(
                    "(SELECT {function}({value}) FROM notes t \
                     LEFT JOIN notes ta ON ta.sidecar_path = t.path{tasks}{joins} \
                     WHERE t.id IN ({neighbours}) AND t.id <> {{0}}{filter})"
                ),
            })
        };
        self.scope = outer;
        match sql {
            Some(sql) => T::new(Node::Call(sql, vec![row, asset]), ty, r.span),
            None => T::invalid(r.span),
        }
    }
}

/// A `from` condition and what is known about its rows.
#[derive(Debug)]
pub(crate) struct Sourced {
    pub sql: String,
    pub kind: SourceKind,
    /// The indexes that can drive it; empty if it is a scan.
    pub indexes: Vec<&'static str>,
    pub types: Option<BTreeSet<String>>,
    /// The first `type:` in it.
    pub type_span: Option<ByteRange>,
    /// How to count the notes it selects.
    pub rows: SourceRows,
}

fn binary(sql: &str, a: T, b: T, kind: Kind, span: ByteRange) -> T {
    if a.ty == Ty::Error || b.ty == Ty::Error {
        return T::invalid(span);
    }
    T::new(
        Node::Call(sql.to_owned(), vec![a, b]),
        Ty::Known(kind),
        span,
    )
}

/// The conditions that `t` is the `and` of.
fn conjuncts(t: &T) -> Vec<&T> {
    match &t.node {
        Node::Chain(" AND ", of) => of.iter().flat_map(conjuncts).collect(),
        _ => vec![t],
    }
}

/// The type named by a top-level `type = "x"` of a rollup's filter.
fn type_filter(filter: &Expr, tasks: bool) -> Option<(&str, ByteRange)> {
    match &filter.kind {
        ExprKind::And(of) => of.iter().find_map(|e| type_filter(e, tasks)),
        ExprKind::Compare(a, "=", b) => match (&a.kind, &b.kind) {
            (ExprKind::Ref(r), ExprKind::Str(name)) | (ExprKind::Str(name), ExprKind::Ref(r))
                if r.name == "type" && r.note == tasks && !r.file && !r.this =>
            {
                Some((name, filter.span))
            }
            _ => None,
        },
        _ => None,
    }
}
