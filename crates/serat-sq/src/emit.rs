//! Lowering: the passes of lowering.md §5 over the typed tree, ending in one
//! `WITH ... SELECT`. Every piece of text here is the compiler's own; the query's
//! literals and names are parameters.

use std::collections::BTreeSet;

use serat_core::ByteRange;

use crate::ast::{Clause, Expr, LetValue, Query};
use crate::check::{Checker, Cx, Grouped, Let, Scope, column_kind};
use crate::diag::{Code, Diagnostic};
use crate::ir::{Kind, Node, T, Ty};
use crate::limits;
use crate::{Compiled, Context};
use serat_core::query::{Column, ColumnKind, Param, Plan, RollupPlan, SourceKind, View, ViewKind};

/// Where an expression is being written.
pub(crate) enum Mode<'a> {
    /// Over the tables themselves.
    Direct,
    /// Over an earlier stage, aliased `s`.
    Stage,
    /// Over the grouped stage: keys and aggregates. Arguments of aggregates are
    /// collected as columns `a1`, ... of the stage being grouped.
    Grouped {
        keys: &'a [T],
        arguments: &'a mut Vec<String>,
    },
}

pub(crate) struct Emitter<'a> {
    scope: &'a mut Scope,
    /// The text passed the size limit; it is being discarded.
    pub overflow: bool,
}

impl<'a> Emitter<'a> {
    pub(crate) fn new(scope: &'a mut Scope) -> Self {
        Self {
            scope,
            overflow: false,
        }
    }

    /// The row source being written over.
    pub(crate) fn scope(&self) -> &Scope {
        self.scope
    }

    /// The SQL of `t`. `positive` marks a condition reached through `and` and `or`
    /// alone, where NULL and false cannot be told apart (lowering.md §4).
    pub(crate) fn emit(&mut self, t: &T, mode: &mut Mode<'_>, positive: bool) -> String {
        if self.overflow {
            return String::new();
        }
        if let Mode::Grouped { keys, .. } = mode
            && let Some(at) = keys.iter().position(|k| k == t)
        {
            return format!("s.k{}", at + 1);
        }
        let sql = match &t.node {
            Node::Lit(param) => param.clone(),
            Node::Col(at) => {
                self.scope.used.insert(*at);
                match mode {
                    Mode::Direct => self.scope.cols[*at].0.clone(),
                    _ => format!("s.b{}", at + 1),
                }
            }
            Node::Let(at) => format!("s.v{}", at + 1),
            Node::Call(template, args) => {
                let args: Vec<String> = args.iter().map(|a| self.emit(a, mode, false)).collect();
                self.fill(template, &args)
            }
            Node::Chain(op, of) => {
                let of: Vec<String> = of.iter().map(|c| self.emit(c, mode, positive)).collect();
                format!("({})", of.join(op))
            }
            Node::Not(a) => format!("(NOT {})", self.emit(a, mode, false)),
            Node::Compare(op, a, b) => {
                let literal = matches!(a.node, Node::Lit(_)) || matches!(b.node, Node::Lit(_));
                let (l, r) = (self.emit(a, mode, false), self.emit(b, mode, false));
                match *op {
                    "=" if positive && literal => format!("({l} = {r})"),
                    "=" => format!("({l} IS {r})"),
                    "!=" => format!("({l} IS NOT {r})"),
                    op if positive => format!("({l} {op} {r})"),
                    op => format!("ifnull({l} {op} {r}, 0)"),
                }
            }
            Node::In(a, list) => {
                let a = self.emit(a, mode, false);
                let list: Vec<String> = list.iter().map(|v| self.emit(v, mode, false)).collect();
                let sql = format!("{a} IN ({})", list.join(", "));
                if positive {
                    format!("({sql})")
                } else {
                    format!("ifnull({sql}, 0)")
                }
            }
            Node::Nullable(a) => {
                let inner = self.emit(a, mode, positive);
                if positive {
                    inner
                } else {
                    format!("ifnull({inner}, 0)")
                }
            }
            Node::Agg(function, arg) => match (arg, mode) {
                (Some(arg), Mode::Grouped { arguments, .. }) => {
                    let arg = self.emit(arg, &mut Mode::Stage, false);
                    arguments.push(arg);
                    format!("{function}(s.a{})", arguments.len())
                }
                _ => "count(*)".to_owned(),
            },
            // Refused before emission; the statement is never returned.
            Node::Open { .. } | Node::Invalid => "NULL".to_owned(),
        };
        self.bounded(sql)
    }

    fn bounded(&mut self, sql: String) -> String {
        if sql.len() > limits::SQL {
            self.overflow = true;
            return String::new();
        }
        sql
    }

    /// `{0}`, `{1}`, ... replaced by the arguments, stopping once over the limit.
    fn fill(&mut self, template: &str, args: &[String]) -> String {
        let mut out = String::new();
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            let Some(close) = rest[open..].find('}').map(|c| open + c) else {
                break;
            };
            out.push_str(&rest[..open]);
            if let Some(arg) = rest[open + 1..close]
                .parse::<usize>()
                .ok()
                .and_then(|i| args.get(i))
            {
                out.push_str(arg);
            }
            rest = &rest[close + 1..];
            if out.len() > limits::SQL {
                self.overflow = true;
                return String::new();
            }
        }
        out.push_str(rest);
        out
    }
}

/// A sort key: the expression and its direction.
struct Order {
    t: T,
    desc: bool,
}

fn order_term(sql: &str, ty: Ty, desc: bool) -> String {
    let nocase = if ty == Ty::Known(Kind::Text) {
        " COLLATE NOCASE"
    } else {
        ""
    };
    let direction = if desc { "DESC" } else { "ASC" };
    format!("{sql}{nocase} {direction} NULLS LAST")
}

/// A condition that is `done = 0`, or an `and` that holds one: what the partial
/// index on open tasks needs.
fn asks_open(t: &T, scope: &Scope) -> bool {
    match &t.node {
        Node::Chain(" AND ", of) => of.iter().any(|t| asks_open(t, scope)),
        Node::Nullable(inner) => asks_open(inner, scope),
        Node::Call(template, args) if template == "({0} = 0)" => matches!(
            args.first().map(|a| &a.node),
            Some(Node::Col(at)) if scope.cols[*at].0 == format!("{}.done", scope.task)
        ),
        _ => false,
    }
}

/// The conditions that `and` joins at the top of `t`.
fn conjuncts<'a>(t: &'a T, out: &mut Vec<&'a T>) {
    match &t.node {
        Node::Chain(" AND ", of) => of.iter().for_each(|t| conjuncts(t, out)),
        Node::Nullable(inner) => conjuncts(inner, out),
        _ => out.push(t),
    }
}

/// `t` reads no row but the task's: its columns and values, no let and no subquery.
fn task_only(t: &T, scope: &Scope) -> bool {
    match &t.node {
        Node::Col(at) => {
            let sql = &scope.cols[*at].0;
            let column = sql.strip_prefix("CASE WHEN ").unwrap_or(sql);
            column
                .strip_prefix(scope.task)
                .is_some_and(|rest| rest.starts_with('.'))
        }
        Node::Let(_) | Node::Agg(..) | Node::Open { .. } | Node::Invalid => false,
        Node::Call(template, _) if template.contains("SELECT") => false,
        _ => t.children().into_iter().all(|c| task_only(c, scope)),
    }
}

/// The first field or let that `t` reads without being a key or inside an aggregate.
fn ungrouped(t: &T, keys: &[T]) -> Option<ByteRange> {
    if keys.contains(t) {
        return None;
    }
    match &t.node {
        Node::Col(_) | Node::Let(_) | Node::Open { .. } => Some(t.span),
        Node::Agg(..) => None,
        _ => t.children().into_iter().find_map(|c| ungrouped(c, keys)),
    }
}

fn levels(deps: &[Vec<usize>], include: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut level = vec![0; deps.len()];
    for i in 0..deps.len() {
        if include(i) {
            level[i] = 1 + deps[i].iter().map(|&d| level[d]).max().unwrap_or(0);
        }
    }
    level
}

/// The field joins the columns `t` reads need. Lets are not followed.
pub(crate) fn fields_of(t: &T, scope: &Scope, out: &mut BTreeSet<usize>) {
    if let Node::Col(at) = t.node {
        out.extend(scope.cols[at].1);
    }
    for child in t.children() {
        fields_of(child, scope, out);
    }
}

fn lets_of(t: &T) -> Vec<usize> {
    let mut out = Vec::new();
    t.lets(&mut out);
    out
}

pub(crate) fn lower(
    text: &str,
    query: &Query,
    context: &Context<'_>,
    general: bool,
) -> Result<Compiled, Vec<Diagnostic>> {
    let mut c = Checker::new(context, text, query.tasks);
    c.general = general;
    let whole = ByteRange::new(0, text.len());

    // Pass 1: the source.
    let source = query.source.as_ref().map(|s| c.source(s, true));
    c.scope.types = source.as_ref().and_then(|s| s.types.clone());
    c.let_names = query
        .body
        .iter()
        .filter_map(|clause| match clause {
            Clause::Let { name, .. } => Some(name.clone()),
            Clause::Where(_) => None,
        })
        .collect();

    // Pass 2: types and referenced keys, clause by clause in the order written.
    let mut conditions: Vec<T> = Vec::new();
    for clause in &query.body {
        let cx = Cx {
            lets: Some(c.lets.len()),
            aggregates: false,
        };
        match clause {
            Clause::Where(e) => {
                let t = c.expr(e, cx);
                conditions.push(c.condition(t));
            }
            Clause::Let { name, span, value } => {
                if c.lets.len() == limits::LETS {
                    c.error(Code::TooLarge, *span, "too many lets");
                    break;
                }
                if c.name_in_use(name) || c.let_names[..c.lets.len()].contains(name) {
                    c.error(Code::DuplicateName, *span, "the name is in use");
                }
                let (rollups, probes) = (c.rollups.len(), c.probes);
                let tables = std::mem::take(&mut c.tables);
                let value = match value {
                    LetValue::Rollup(r) => c.rollup(r),
                    LetValue::Expr(e) => {
                        let t = c.expr(e, cx);
                        match t.ty {
                            Ty::Open => c.kind_needed(&t),
                            Ty::List(_) => {
                                c.error(Code::KindMismatch, t.span, "a let is one value")
                            }
                            _ => t,
                        }
                    }
                };
                let rollup = (c.rollups.len() > rollups).then_some(rollups);
                let probes_of_let = c.probes - probes;
                c.probes = probes;
                let tables = std::mem::replace(&mut c.tables, tables);
                c.lets.push(Let {
                    value,
                    rollup,
                    probes: probes_of_let,
                    tables,
                });
            }
        }
    }
    let operands = query.source.as_ref().map_or(0, source_atoms)
        + conditions
            .iter()
            .map(|t| match &t.node {
                Node::Chain(" AND ", of) => of.len(),
                _ => 1,
            })
            .sum::<usize>();
    if operands > limits::OPERANDS {
        c.error(Code::TooLarge, whole, "too many conditions");
    }

    let visible = Cx {
        lets: Some(c.lets.len()),
        aggregates: false,
    };
    let grouped = !query.group.is_empty();
    if query.group.len() > limits::ORDER_KEYS || query.sort.len() > limits::ORDER_KEYS {
        c.error(Code::TooLarge, whole, "too many keys");
    }
    let keys: Vec<T> = query
        .group
        .iter()
        .take(limits::ORDER_KEYS)
        .map(|e| scalar(&mut c, e, visible))
        .collect();
    let folded = Cx {
        aggregates: grouped,
        ..visible
    };

    // The selected columns.
    let mut selected: Vec<(T, String, bool)> = Vec::new();
    if query.select.len() > limits::COLUMNS {
        c.error(Code::TooLarge, whole, "too many columns");
    }
    for item in query.select.iter().take(limits::COLUMNS) {
        let t = c.expr(&item.expr, folded);
        let heading = item
            .heading
            .clone()
            .unwrap_or_else(|| text[item.expr.span.start..item.expr.span.end].to_owned());
        let undeclared = t.ty == Ty::Open;
        let t = c.pick(t, Kind::Text);
        selected.push((t, heading, undeclared));
    }
    if query.select.is_empty() {
        let name = if query.tasks { "text" } else { "title" };
        if let Some(key) = query.group.first() {
            // The default column is not a key (lowering.md §5).
            c.error(
                Code::NotGrouped,
                key.span,
                format!("without `select` the column is `{name}`, which is not grouped"),
            );
        } else {
            let sql = if query.tasks {
                "k.text"
            } else {
                "coalesce(n.title, n.file_name)"
            };
            let at = c.scope.column(sql.to_owned(), None);
            let t = T::new(Node::Col(at), Ty::Known(Kind::Text), whole);
            selected.push((t, name.to_owned(), false));
        }
    }

    // Sort keys. An undeclared field sorts numbers first, then text.
    let mut order: Vec<Order> = Vec::new();
    for key in query.sort.iter().take(limits::ORDER_KEYS) {
        let t = c.expr(&key.expr, folded);
        let desc = key.desc;
        match t.ty {
            Ty::Open => {
                let number = c.pick(t.clone(), Kind::Num);
                let as_text = c.pick(t, Kind::Text);
                order.push(Order { t: number, desc });
                order.push(Order { t: as_text, desc });
            }
            Ty::List(_) => {
                c.error(Code::KindMismatch, t.span, "a list has no order");
            }
            _ => order.push(Order { t, desc }),
        }
    }

    // The view.
    let mut view = View {
        kind: ViewKind::Table,
        grouped: false,
        group_kind: None,
        dated: false,
    };
    let (mut group_column, mut date_column) = (None, None);
    if let Some(v) = &query.view {
        view.kind = match v.kind.as_str() {
            "list" => ViewKind::List,
            "board" => ViewKind::Board,
            "calendar" => ViewKind::Calendar,
            "gallery" => ViewKind::Gallery,
            _ => ViewKind::Table,
        };
        let misplaced = (grouped && (v.on.is_some() || v.group.is_some()))
            || (v.on.is_some() && view.kind != ViewKind::Calendar)
            || (view.kind == ViewKind::Board && v.group.is_none())
            || (view.kind == ViewKind::Calendar && v.on.is_none());
        if misplaced {
            c.error(
                Code::SyntaxError,
                v.span,
                "a board needs `group by`, a calendar needs `on`; neither follows a fold",
            );
        } else {
            group_column = v.group.as_ref().map(|e| scalar(&mut c, e, visible));
            date_column = v.on.as_ref().map(|e| {
                let t = scalar(&mut c, e, visible);
                if !matches!(t.ty, Ty::Known(Kind::Date) | Ty::Error) {
                    return c.error(Code::KindMismatch, t.span, "a calendar is on a date");
                }
                t
            });
        }
    }
    view.grouped = group_column.is_some();
    view.group_kind = group_column.as_ref().map(|t| column_kind(t.ty));
    view.dated = date_column.is_some();

    if grouped {
        let bad: Vec<ByteRange> = selected
            .iter()
            .map(|(t, ..)| t)
            .chain(order.iter().map(|o| &o.t))
            .filter_map(|t| ungrouped(t, &keys))
            .collect();
        for span in bad {
            c.error(
                Code::NotGrouped,
                span,
                "not a `group by` key or an aggregate",
            );
        }
    }
    c.finish_deps();
    if !c.errors.is_empty() {
        return Err(c.errors);
    }
    assemble(
        c,
        query,
        context,
        source,
        conditions,
        keys,
        selected,
        order,
        group_column,
        date_column,
        view,
    )
}

/// A `group by` or `on` expression: one value of a known kind.
fn scalar(c: &mut Checker<'_>, e: &Expr, cx: Cx) -> T {
    let t = c.expr(e, cx);
    match t.ty {
        Ty::Open => c.kind_needed(&t),
        Ty::List(_) => c.error(Code::KindMismatch, t.span, "a single value is needed"),
        _ => t,
    }
}

fn source_atoms(source: &crate::ast::Source) -> usize {
    use crate::ast::Source;
    match source {
        Source::And(of) | Source::Or(of) => of.iter().map(source_atoms).sum(),
        Source::Not(inner) => source_atoms(inner),
        _ => 1,
    }
}

/// Passes 3 to 7: joins, stages, columns, order and limit.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn assemble(
    mut c: Checker<'_>,
    query: &Query,
    context: &Context<'_>,
    source: Option<crate::check::Sourced>,
    conditions: Vec<T>,
    keys: Vec<T>,
    selected: Vec<(T, String, bool)>,
    order: Vec<Order>,
    group_column: Option<T>,
    date_column: Option<T>,
    view: View,
) -> Result<Compiled, Vec<Diagnostic>> {
    let grouped = !query.group.is_empty();
    let cap = query
        .limit
        .unwrap_or(u64::MAX)
        .min(u64::from(context.row_cap) + 1);
    let cap_param = c.named(":cap", Param::Int(i64::try_from(cap).unwrap_or(i64::MAX)));

    // Which lets decide which rows come back, directly or through another let: in a
    // folded query also what is selected or grouped on. The other lets a clause reads
    // are computed after the limit, and a let no clause reads is not computed at all.
    let deps: Vec<Vec<usize>> = c.lets.iter().map(|l| lets_of(&l.value)).collect();
    let reaches = |from: BTreeSet<usize>| {
        let mut all = from;
        for i in (0..deps.len()).rev() {
            if all.contains(&i) {
                all.extend(deps[i].iter().copied());
            }
        }
        all
    };
    let deciding: Vec<&T> = conditions
        .iter()
        .chain(order.iter().map(|o| &o.t))
        .chain(&group_column)
        .chain(&date_column)
        .collect();
    let shown: Vec<&T> = selected.iter().map(|(t, ..)| t).chain(&keys).collect();
    let used = reaches(
        deciding
            .iter()
            .chain(&shown)
            .flat_map(|t| lets_of(t))
            .collect(),
    );
    let needed = if grouped {
        used.clone()
    } else {
        reaches(deciding.iter().flat_map(|t| lets_of(t)).collect())
    };
    let early = levels(&deps, |i| needed.contains(&i));
    let is_late = |i: usize| used.contains(&i) && !needed.contains(&i);
    let late = {
        // Early lets are already there for a late one, so they count as level 0.
        let deps: Vec<Vec<usize>> = deps
            .iter()
            .map(|d| d.iter().copied().filter(|i| !needed.contains(i)).collect())
            .collect();
        levels(&deps, is_late)
    };
    let stages = early.iter().copied().max().unwrap_or(0);
    let late_stages = late.iter().copied().max().unwrap_or(0);
    // A field that decides the rows is joined before the limit, one that is only shown
    // after it, for the page (ADR-0022 Amendment 2). A fold reads every field early.
    let read = |of: &[&T], lets: &dyn Fn(usize) -> bool| {
        let mut out = BTreeSet::new();
        let values = c.lets.iter().enumerate().filter(|(i, _)| lets(*i));
        for t in of.iter().copied().chain(values.map(|(_, l)| &l.value)) {
            fields_of(t, &c.scope, &mut out);
        }
        out
    };
    let mut early_fields = read(&deciding, &|i| needed.contains(&i));
    let shown_fields = read(&shown, &is_late);
    if grouped || (c.general && !early_fields.is_empty()) {
        early_fields.extend(&shown_fields);
    }
    let paged = !shown_fields.is_subset(&early_fields);
    for (i, l) in c.lets.iter().enumerate() {
        if used.contains(&i) {
            c.probes += l.probes;
            c.tables.extend(&l.tables);
        }
        if let Some(r) = l.rollup {
            let rollup = &mut c.rollups[r];
            rollup.after_limit = !needed.contains(&i);
            rollup.grouped =
                !c.general && used.contains(&i) && needed.contains(&i) && !rollup.links_only;
        }
    }
    let rollups: Vec<_> = c
        .lets
        .iter()
        .enumerate()
        .filter(|(i, _)| used.contains(i))
        .filter_map(|(_, l)| l.rollup.map(|r| c.rollups[r].clone()))
        .collect();
    let condition_levels: Vec<usize> = conditions
        .iter()
        .map(|t| lets_of(t).iter().map(|&i| early[i]).max().unwrap_or(0))
        .collect();

    let open_tasks = conditions
        .iter()
        .zip(&condition_levels)
        .any(|(t, level)| *level == 0 && asks_open(t, &c.scope));
    let mut lets = std::mem::take(&mut c.lets);
    let tasks = query.tasks;
    // Fixed columns of the first stage.
    let mut fixed = vec![
        "n.id AS note_id".to_owned(),
        "n.hash AS base_hash".to_owned(),
        "n.kind = 'note' AS patchable".to_owned(),
        "coalesce(a.path, n.path) AS path".to_owned(),
    ];
    if tasks {
        fixed.push("k.id AS task_id".to_owned());
    }

    // Cells that can be traced to a field row (lowering.md §6).
    let anchors: Vec<Option<(usize, usize, String)>> = selected
        .iter()
        .map(|(t, ..)| {
            let used = t.field.as_ref().filter(|u| !u.list && !grouped)?;
            let Node::Col(at) = t.node else { return None };
            let pivot = c.scope.cols[at].1?;
            let alias = c.scope.alias(pivot);
            let id = c.scope.column(format!("{alias}.id"), Some(pivot));
            let raw = c.scope.column(format!("{alias}.val_text"), Some(pivot));
            Some((id, raw, used.param.clone()))
        })
        .collect();
    c.probes += anchors.iter().flatten().count();
    // A list cell is a subquery for each row; `file.tags` reads two tables.
    c.probes += selected
        .iter()
        .filter(|(t, ..)| matches!(t.ty, Ty::List(_)))
        .map(|(t, ..)| match &t.field {
            Some(used) if used.key == "file.tags" => 2,
            _ => 1,
        })
        .sum::<usize>();

    // In `from tasks` the early fields of a note are joined once, in the CTE `nf`, and
    // not once for each of its tasks.
    let per_note = tasks && !grouped && !c.general && !early_fields.is_empty();
    let mut note_columns: Vec<(usize, String)> = Vec::new();
    if per_note {
        for (at, (sql, pivot)) in c.scope.cols.iter_mut().enumerate() {
            if pivot.is_some_and(|p| early_fields.contains(&p)) {
                let joined = std::mem::replace(sql, format!("nf.b{}", at + 1));
                note_columns.push((at, joined));
            }
        }
    }

    // Every rollup that decides the rows and reads more than links is computed in one
    // grouped pass, over `base`: a rollup reads no let, so it is of level 1.
    let grouped_ctes = group_rollups(&mut lets, &c.grouped, &c.rollups, &mut c.scope, tasks);

    let tables = &mut c.tables;
    tables.insert("notes");
    if tasks {
        tables.insert("tasks");
    }
    let mut e = Emitter::new(&mut c.scope);
    let mut order_tail = Vec::new();

    // Pass 5: the lets, level by level.
    let grouped_pass = !grouped_ctes.is_empty();
    let mut ctes = grouped_ctes;
    let mut previous = "base".to_owned();
    let stage = |ctes: &mut Vec<String>, previous: &mut String, name: String, body: String| {
        ctes.push(format!("{name} AS MATERIALIZED ({body})"));
        *previous = name;
    };
    let mut base_where: Vec<String> = Vec::new();
    for (t, _) in conditions
        .iter()
        .zip(&condition_levels)
        .filter(|(_, l)| **l == 0)
    {
        base_where.push(e.emit(t, &mut Mode::Direct, true));
    }
    // What `nf` can ask of the tasks before it joins a note to them. `base` asks it
    // again, of each task.
    let mut task_where: Vec<String> = Vec::new();
    if per_note {
        let mut parts = Vec::new();
        for (t, _) in conditions
            .iter()
            .zip(&condition_levels)
            .filter(|(_, l)| **l == 0)
        {
            conjuncts(t, &mut parts);
        }
        for t in parts {
            if task_only(t, e.scope) {
                task_where.push(e.emit(t, &mut Mode::Direct, true));
            }
        }
    }
    let let_stage = |e: &mut Emitter<'_>,
                     ctes: &mut Vec<String>,
                     previous: &mut String,
                     name: String,
                     level: &[usize],
                     at: usize,
                     filtered: bool| {
        let columns: Vec<String> = lets
            .iter()
            .enumerate()
            .filter(|(i, _)| level[*i] == at)
            .map(|(i, l)| {
                let sql = e.emit(&l.value, &mut Mode::Stage, false);
                format!("{sql} AS v{}", i + 1)
            })
            .collect();
        let mut body = format!("SELECT s.*, {} FROM {previous} AS s", columns.join(", "));
        if filtered {
            let filter: Vec<String> = conditions
                .iter()
                .zip(&condition_levels)
                .filter(|(_, l)| **l + 1 == at && **l > 0)
                .map(|(t, _)| e.emit(t, &mut Mode::Stage, true))
                .collect();
            if !filter.is_empty() {
                body.push_str(&format!(" WHERE {}", filter.join(" AND ")));
            }
        }
        stage(ctes, previous, name, body);
    };
    for at in 1..=stages {
        let_stage(
            &mut e,
            &mut ctes,
            &mut previous,
            format!("l{at}"),
            &early,
            at,
            true,
        );
    }
    let last_filter: Vec<String> = conditions
        .iter()
        .zip(&condition_levels)
        .filter(|(_, l)| **l == stages && stages > 0)
        .map(|(t, _)| e.emit(t, &mut Mode::Stage, true))
        .collect();
    let last_filter = if last_filter.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", last_filter.join(" AND "))
    };

    // Passes 6 and 7.
    let staged = paged || late_stages > 0;
    let mut pivot_at = None;
    let mut columns = Vec::new();
    let statement = if grouped {
        let mut arguments = Vec::new();
        let mut mode = Mode::Grouped {
            keys: &keys,
            arguments: &mut arguments,
        };
        let mut out = Vec::new();
        for (i, (t, heading, _)) in selected.iter().enumerate() {
            let name = format!("c{}", i + 1);
            out.push(format!("{} AS {name}", e.emit(t, &mut mode, false)));
            columns.push(Column {
                name,
                heading: heading.clone(),
                kind: column_kind(t.ty),
                anchor: false,
            });
        }
        for o in &order {
            let sql = e.emit(&o.t, &mut mode, false);
            order_tail.push(order_term(&sql, o.t.ty, o.desc));
        }
        let mut inner = Vec::new();
        let mut by = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            let sql = e.emit(key, &mut Mode::Stage, false);
            inner.push(format!("{sql} AS k{}", i + 1));
            by.push(format!("s.k{}", i + 1));
            order_tail.push(order_term(&format!("s.k{}", i + 1), Ty::Error, false));
        }
        for (i, sql) in arguments.iter().enumerate() {
            inner.push(format!("{sql} AS a{}", i + 1));
        }
        let body = format!(
            "SELECT {} FROM {previous} AS s{last_filter}",
            inner.join(", ")
        );
        stage(&mut ctes, &mut previous, "g".to_owned(), body);
        format!(
            "SELECT {} FROM g AS s GROUP BY {} ORDER BY {} LIMIT {cap_param}",
            out.join(", "),
            by.join(", "),
            order_tail.join(", ")
        )
    } else {
        // Sort keys, the view's columns and the final tie-breaks.
        let mut extra = Vec::new();
        let mut terms: Vec<(String, Ty, bool)> = Vec::new();
        if let Some(t) = &group_column {
            let sql = e.emit(t, &mut Mode::Stage, false);
            extra.push((sql, "grp".to_owned()));
            terms.push(("grp".to_owned(), t.ty, false));
            // Then exactly, so that `Ada` and `ada` stay two runs of rows.
            terms.push(("grp".to_owned(), Ty::Error, false));
        }
        if let Some(t) = &date_column {
            let sql = e.emit(t, &mut Mode::Stage, false);
            extra.push((sql, "on_date".to_owned()));
        }
        for (i, o) in order.iter().enumerate() {
            let sql = e.emit(&o.t, &mut Mode::Stage, false);
            let name = format!("o{}", i + 1);
            extra.push((sql, name.clone()));
            terms.push((name, o.t.ty, o.desc));
        }
        let order_by = |of: &dyn Fn(&str) -> String| {
            let mut all: Vec<String> = terms
                .iter()
                .map(|(name, ty, desc)| order_term(&of(name), *ty, *desc))
                .collect();
            all.push("s.path ASC".to_owned());
            if tasks {
                all.push("s.task_id ASC".to_owned());
            }
            all.join(", ")
        };
        // The source of a sort key in the stage that computes it.
        let computed = |name: &str| {
            extra
                .iter()
                .find(|(_, n)| n == name)
                .map_or_else(String::new, |(sql, _)| sql.clone())
        };
        let mut final_order = order_by(&computed);
        let mut final_limit = format!(" LIMIT {cap_param}");
        let mut final_filter = last_filter.clone();
        if staged {
            let mut keep = vec!["s.*".to_owned()];
            keep.extend(extra.iter().map(|(sql, name)| format!("{sql} AS {name}")));
            let body = format!(
                "SELECT {} FROM {previous} AS s{last_filter} ORDER BY {final_order}{final_limit}",
                keep.join(", ")
            );
            stage(&mut ctes, &mut previous, "pg".to_owned(), body);
            if paged {
                // Written once the later stages have said which fields they read.
                pivot_at = Some(ctes.len());
                previous = "pv".to_owned();
            }
            for at in 1..=late_stages {
                let_stage(
                    &mut e,
                    &mut ctes,
                    &mut previous,
                    format!("d{at}"),
                    &late,
                    at,
                    false,
                );
            }
            final_order = order_by(&|name| format!("s.{name}"));
            final_limit.clear();
            final_filter.clear();
        }

        let mut out = vec![
            "s.note_id".to_owned(),
            "s.base_hash".to_owned(),
            "s.patchable".to_owned(),
            "s.path".to_owned(),
        ];
        if tasks {
            out.push("s.task_id".to_owned());
        }
        for (sql, name) in &extra {
            if name == "grp" || name == "on_date" {
                let sql = if staged {
                    format!("s.{name}")
                } else {
                    sql.clone()
                };
                out.push(format!("{sql} AS {name}"));
            }
        }
        for (i, ((t, heading, undeclared), anchor)) in selected.iter().zip(&anchors).enumerate() {
            let name = format!("c{}", i + 1);
            out.push(format!("{} AS {name}", e.emit(t, &mut Mode::Stage, false)));
            if let Some((id, raw, key)) = anchor {
                let column = |e: &mut Emitter<'_>, at: usize| {
                    let t = T::new(Node::Col(at), Ty::Error, t.span);
                    e.emit(&t, &mut Mode::Stage, false)
                };
                out.push(format!("{} AS {name}_fid", column(&mut e, *id)));
                out.push(format!("{} AS {name}_raw", column(&mut e, *raw)));
                out.push(format!(
                    "(SELECT count(*) FROM fields x WHERE x.note_id = s.note_id AND x.key = {key} \
                     AND x.on_task = 0) AS {name}_n"
                ));
            }
            columns.push(Column {
                name,
                heading: heading.clone(),
                kind: if *undeclared {
                    ColumnKind::Any
                } else {
                    column_kind(t.ty)
                },
                anchor: anchor.is_some(),
            });
        }
        format!(
            "SELECT {} FROM {previous} AS s{final_filter} ORDER BY {final_order}{final_limit}",
            out.join(", ")
        )
    };

    let mut overflow = e.overflow;

    // Pass 3, last because only now is it known which columns are read.
    let id = if per_note { "t0.note_id" } else { "n.id" };
    let is_early = |p: usize| early_fields.contains(&p);
    let (early_joins, early_pivots) = c.scope.joins(id, is_early);
    let (late_joins, late_pivots) = c.scope.joins("s.note_id", |p| !is_early(p));
    if early_pivots + late_pivots > limits::KEYS {
        return Err(vec![Diagnostic::new(
            Code::TooLarge,
            ByteRange::new(0, c.text.len()),
            "more than 40 different fields",
        )]);
    }
    let mut pivoted = vec!["s.*".to_owned()];
    for &at in &c.scope.used {
        let (sql, pivot) = &c.scope.cols[at];
        let stage = match pivot {
            Some(p) if !is_early(*p) => &mut pivoted,
            _ => &mut fixed,
        };
        stage.push(format!("{sql} AS b{}", at + 1));
    }
    // With `nf`, the notes drive: the sidecar is looked up once for a note, not once
    // for a task. `CROSS JOIN` fixes that order (lowering.md §5 pass 5).
    let from = match (tasks, per_note) {
        (true, true) => {
            "nf CROSS JOIN notes n ON n.id = nf.note_id \
             LEFT JOIN notes a ON a.sidecar_path = n.path \
             CROSS JOIN tasks k ON k.note_id = n.id"
        }
        (true, false) => {
            "tasks k JOIN notes n ON n.id = k.note_id LEFT JOIN notes a ON a.sidecar_path = n.path"
        }
        (false, _) => "notes n LEFT JOIN notes a ON a.sidecar_path = n.path",
    };
    let base_joins = if per_note { "" } else { early_joins.as_str() };
    let mut wheres = Vec::new();
    if !tasks {
        // A sidecar stands for its asset (ADR-0005), which is not returned twice.
        wheres.push("NOT (n.kind = 'asset' AND n.sidecar_path IS NOT NULL)".to_owned());
    }
    if let Some(source) = &source {
        wheres.push(source.sql.clone());
    }
    wheres.extend(base_where);
    let mut base = format!("SELECT {} FROM {from}{base_joins}", fixed.join(", "));
    if !wheres.is_empty() {
        base.push_str(&format!(" WHERE {}", wheres.join(" AND ")));
    }
    if let Some(at) = pivot_at {
        let columns = pivoted.join(", ");
        ctes.insert(
            at,
            format!("pv AS MATERIALIZED (SELECT {columns} FROM pg AS s{late_joins})"),
        );
    }
    // Over `nf` the base is one row per task and read once, so it is not copied out.
    // The grouped pass reads it at least twice (ADR-0022 Amendment 6, *The grouped
    // pass*).
    let materialized = if per_note && !grouped_pass {
        "NOT MATERIALIZED"
    } else {
        "MATERIALIZED"
    };
    ctes.insert(0, format!("base AS {materialized} ({base})"));
    if per_note {
        let columns: String = note_columns
            .iter()
            .filter(|(at, _)| c.scope.used.contains(at))
            .map(|(at, sql)| format!(", {sql} AS b{}", at + 1))
            .collect();
        // Only the notes with a task the query can return.
        let tasks_asked = if task_where.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", task_where.join(" AND "))
        };
        ctes.insert(
            0,
            format!(
                "nf AS MATERIALIZED (SELECT t0.note_id{columns} \
                 FROM (SELECT DISTINCT note_id FROM tasks k{tasks_asked}) AS t0{early_joins})"
            ),
        );
    }
    if rollups.iter().any(|r| r.out && (r.links_only || r.grouped)) {
        ctes.insert(0, crate::check::SIDECARS.to_owned());
    }
    let sql = format!("WITH {} {statement}", ctes.join(", "));
    overflow |= sql.len() > limits::SQL;
    if overflow {
        return Err(vec![Diagnostic::new(
            Code::TooLarge,
            ByteRange::new(0, c.text.len()),
            "the query expands to more than 256 KiB of SQL",
        )]);
    }

    let mut indexes = source.as_ref().map_or_else(Vec::new, |s| s.indexes.clone());
    let full_scan = indexes.is_empty() && !open_tasks;
    // A tag condition and `file.tags` read a note's own entries of this index
    // (ADR-0022 Amendment 5). It drives no source, so it is listed only after
    // `full_scan` is settled. No text of the query is in the SQL.
    if sql.contains("l.kind = 'tag'") {
        indexes.push("ix_links_tag");
    }
    if open_tasks {
        indexes.push("ix_tasks_open");
    }
    if early_pivots + late_pivots > 0 {
        indexes.push("ix_fields_note_key");
    }
    let plan = Plan {
        source: if tasks {
            SourceKind::Tasks
        } else {
            source.as_ref().map_or(SourceKind::All, |s| s.kind)
        },
        source_rows: source.as_ref().map(|s| s.rows.clone()).unwrap_or_default(),
        tables: c.tables.iter().copied().collect(),
        indexes,
        full_scan,
        early_pivots,
        late_pivots,
        per_note,
        probes: c.probes,
        rollups: rollups.clone(),
        stages: stages + late_stages,
        row_cap: cap,
    };
    let params = c
        .params
        .into_iter()
        .filter(|(name, _)| names(&sql, name))
        .collect();
    Ok(Compiled {
        sql,
        params,
        columns,
        view,
        warnings: c.warnings,
        plan,
        deps: c.deps,
    })
}

/// The CTEs of the grouped pass (ADR-0022 Amendment 3), and in place of each grouped
/// rollup the read of its row. `nbo` and `nbi` hold each (row, neighbour) once, one
/// for each direction; `nvN` reads each distinct neighbour once; `rvN` aggregates.
fn group_rollups(
    lets: &mut [Let],
    parts: &[Grouped],
    rollups: &[RollupPlan],
    scope: &mut Scope,
    tasks: bool,
) -> Vec<String> {
    let mut ctes = Vec::new();
    let mut directions = BTreeSet::new();
    for l in lets {
        let Some(at) = l.rollup.filter(|&r| rollups[r].grouped) else {
            continue;
        };
        let (plan, part) = (&rollups[at], &parts[at]);
        let Node::Call(_, args) = &l.value.node else {
            continue;
        };
        // The row and its asset, as `base` names them.
        let columns: Vec<usize> = args
            .iter()
            .filter_map(|a| match a.node {
                Node::Col(at) => Some(at),
                _ => None,
            })
            .collect();
        let (row, asset) = (columns[0], columns[1]);
        scope.used.insert(row);

        let nb = if plan.out { "nbo" } else { "nbi" };
        if !plan.out {
            scope.used.insert(asset);
        }
        if directions.insert(plan.out) {
            // A task's note is one row here, however many of its tasks are.
            let rows = match (tasks, plan.out) {
                (false, _) => "base".to_owned(),
                (true, true) => "(SELECT DISTINCT note_id FROM base)".to_owned(),
                (true, false) => format!("(SELECT DISTINCT note_id, b{} FROM base)", asset + 1),
            };
            let pairs = if plan.out {
                "SELECT DISTINCT s.note_id, coalesce((SELECT sd.sidecar FROM sd \
                 WHERE sd.asset = l.dst_note), l.dst_note) AS other"
                    .to_owned()
            } else {
                "SELECT DISTINCT s.note_id, l.src_note AS other".to_owned()
            };
            let link = if plan.out {
                "l.src_note = s.note_id WHERE l.dst_note IS NOT NULL".to_owned()
            } else {
                format!("l.dst_note IN (s.note_id, s.b{})", asset + 1)
            };
            ctes.push(format!(
                "{nb} AS MATERIALIZED ({pairs} FROM {rows} AS s CROSS JOIN links l ON {link})"
            ));
        }

        // `notes` and the asset are joined only for an attribute that needs them.
        let text = || {
            let filters = part.narrow.iter().chain(&part.keep);
            let rest = part.value.iter().chain([&part.value_join, &part.joins]);
            filters.chain(rest).map(String::as_str)
        };
        let of_asset = text().any(|sql| reads(sql, "ta", None));
        let of_note = of_asset || text().any(|sql| reads(sql, "t", Some("id")));
        // In id order, so that the reads of one page come together (Amendment 4
        // decision 2).
        let mut from = format!("(SELECT other AS id FROM {nb} GROUP BY other)");
        if of_note {
            from.push_str(" AS q CROSS JOIN notes t ON t.id = q.id");
        } else {
            from.push_str(" AS t");
        }
        from.push_str(&part.value_join);
        if of_asset {
            from.push_str(" LEFT JOIN notes ta ON ta.sidecar_path = t.path");
        }
        if plan.tasks {
            from.push_str(" CROSS JOIN tasks tk ON tk.note_id = t.id");
        }
        from.push_str(&part.joins);

        let mut select = "SELECT t.id AS other".to_owned();
        // No condition on a joined field goes in `nv`'s `WHERE`: it would let SQLite
        // start from a value index and read the whole vault's rows of that key. The
        // other conditions do, so that only the rows they keep are joined. The one
        // exception is the value, whose own join is a `CROSS JOIN` that fixes the order.
        let mut tests = vec!["nb.other <> nb.note_id"];
        if !part.keep.is_empty() {
            select.push_str(&format!(", ({}) AS keep", part.keep.join(" AND ")));
            tests.push("nv.keep");
        }
        let mut narrow = part.narrow.clone();
        if let Some(value) = &part.value {
            select.push_str(&format!(", {value} AS v"));
            narrow.push(format!("{value} IS NOT NULL"));
        }
        if plan.tasks {
            select.push_str(", tk.id AS task_id");
        }
        let n = at + 1;
        let mut body = format!("{select} FROM {from}");
        if !narrow.is_empty() {
            body.push_str(&format!(" WHERE {}", narrow.join(" AND ")));
        }
        ctes.push(format!("nv{n} AS MATERIALIZED ({body})"));

        // `total` and `avg` add in the order the correlated form does.
        let order = if plan.tasks {
            "nv.other, nv.task_id"
        } else {
            "nv.other"
        };
        let aggregate = match (part.function.as_str(), &part.value) {
            (f @ ("total" | "avg"), Some(_)) => format!("{f}(nv.v ORDER BY {order})"),
            (f, Some(_)) => format!("{f}(nv.v)"),
            (f, None) => format!("{f}(*)"),
        };
        ctes.push(format!(
            "rv{n} AS MATERIALIZED (SELECT nb.note_id, {aggregate} AS v FROM {nb} AS nb \
             CROSS JOIN nv{n} AS nv ON nv.other = nb.other WHERE {} \
             GROUP BY nb.note_id)",
            tests.join(" AND ")
        ));

        let read = format!("(SELECT v FROM rv{n} WHERE rv{n}.note_id = {{0}})");
        // Over nothing a sum and a count are 0; the others are missing.
        let read = match part.function.as_str() {
            "total" => format!("ifnull({read}, 0.0)"),
            "count" => format!("ifnull({read}, 0)"),
            _ => read,
        };
        let row = args[0].clone();
        l.value.node = Node::Call(read, vec![row]);
    }
    ctes
}

/// Whether `sql`, a fragment of the compiler's own, names a column of `alias` other
/// than `but`. The query's literals are parameters, so none can be mistaken for one.
fn reads(sql: &str, alias: &str, but: Option<&str>) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let named = format!("{alias}.");
    sql.match_indices(&named).any(|(at, _)| {
        let column = sql[at + named.len()..].split(|c| !word(c)).next();
        !sql[..at].ends_with(word) && column != but
    })
}

/// Whether `sql` names the parameter, and not only a longer one.
fn names(sql: &str, name: &str) -> bool {
    sql.match_indices(name).any(|(at, _)| {
        !sql[at + name.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
    })
}
