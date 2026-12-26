//! Every expression and query in a statement.
//!
//! `sqlparser` can write this itself with its feature `visitor`. That is code
//! for the whole of SQL in every dialect, and it made the first build of an
//! application with a database seven seconds longer.

use sqlparser::ast::{
    AccessExpr, Array, Assignment, ConnectByKind, Delete, Distinct, Expr, FromTable, Function,
    FunctionArg, FunctionArgExpr, FunctionArgumentClause, FunctionArguments, GroupByExpr, InTarget,
    Insert, Interval, JoinConstraint, JoinOperator, LimitClause, NamedWindowExpr, OnConflictAction,
    OnInsert, OrderBy, OrderByExpr, OrderByKind, Query, Select, SelectItem, SetExpr, Statement,
    Subscript, TableFactor, TableWithJoins, Update, UpdateTableFromKind, WindowSpec, WindowType,
};

type Result = std::result::Result<(), String>;

pub(crate) trait Walker {
    /// Before what is in the query.
    fn enter(&mut self, query: &Query) -> Result;
    /// After it.
    fn leave(&mut self);
    /// Before what is in the expression.
    fn expression(&mut self, expression: &Expr) -> Result;
}

pub(crate) fn statement(walker: &mut dyn Walker, statement: &Statement) -> Result {
    match statement {
        Statement::Query(inner) => query(walker, inner),
        Statement::Insert(inner) => insert(walker, inner),
        Statement::Update(inner) => update(walker, inner),
        Statement::Delete(inner) => delete(walker, inner),
        // The rest has no columns that are checked.
        _ => Ok(()),
    }
}

fn query(walker: &mut dyn Walker, query: &Query) -> Result {
    walker.enter(query)?;
    for table in query.with.iter().flat_map(|with| &with.cte_tables) {
        self::query(walker, &table.query)?;
    }
    body(walker, &query.body)?;
    match &query.order_by {
        Some(OrderBy {
            kind: OrderByKind::Expressions(list),
            ..
        }) => orders(walker, list)?,
        Some(OrderBy {
            kind: OrderByKind::All(_),
            ..
        })
        | None => {}
    }
    match &query.limit_clause {
        Some(LimitClause::LimitOffset {
            limit,
            offset,
            limit_by,
        }) => {
            all(walker, limit)?;
            all(walker, offset.iter().map(|offset| &offset.value))?;
            all(walker, limit_by)?;
        }
        Some(LimitClause::OffsetCommaLimit { offset, limit }) => all(walker, [offset, limit])?,
        None => {}
    }
    let fetched = query
        .fetch
        .iter()
        .filter_map(|fetch| fetch.quantity.as_ref());
    all(walker, fetched)?;
    walker.leave();
    Ok(())
}

fn body(walker: &mut dyn Walker, set: &SetExpr) -> Result {
    match set {
        SetExpr::Select(select) => self::select(walker, select),
        SetExpr::Query(inner) => query(walker, inner),
        SetExpr::SetOperation { left, right, .. } => {
            body(walker, left)?;
            body(walker, right)
        }
        SetExpr::Values(values) => values
            .rows
            .iter()
            .try_for_each(|row| all(walker, &row.content)),
        SetExpr::Insert(inner)
        | SetExpr::Update(inner)
        | SetExpr::Delete(inner)
        | SetExpr::Merge(inner) => statement(walker, inner),
        SetExpr::Table(_) => Ok(()),
    }
}

fn select(walker: &mut dyn Walker, select: &Select) -> Result {
    if let Some(Distinct::On(list)) = &select.distinct {
        all(walker, list)?;
    }
    items(walker, &select.projection)?;
    tables(walker, &select.from)?;
    all(walker, &select.prewhere)?;
    all(walker, &select.selection)?;
    for part in &select.connect_by {
        match part {
            ConnectByKind::ConnectBy { relationships, .. } => all(walker, relationships)?,
            ConnectByKind::StartWith { condition, .. } => expression(walker, condition)?,
        }
    }
    match &select.group_by {
        GroupByExpr::Expressions(list, _) => all(walker, list)?,
        GroupByExpr::All(_) => {}
    }
    all(walker, &select.cluster_by)?;
    all(walker, &select.distribute_by)?;
    orders(walker, &select.sort_by)?;
    all(walker, &select.having)?;
    for named in &select.named_window {
        if let NamedWindowExpr::WindowSpec(window) = &named.1 {
            self::window(walker, window)?;
        }
    }
    all(walker, &select.qualify)
}

fn insert(walker: &mut dyn Walker, insert: &Insert) -> Result {
    if let Some(source) = &insert.source {
        query(walker, source)?;
    }
    assignments(walker, &insert.assignments)?;
    match &insert.on {
        Some(OnInsert::DuplicateKeyUpdate(list)) => assignments(walker, list)?,
        Some(OnInsert::OnConflict(conflict)) => match &conflict.action {
            OnConflictAction::DoUpdate(update) => {
                assignments(walker, &update.assignments)?;
                all(walker, &update.selection)?;
            }
            OnConflictAction::DoNothing => {}
        },
        _ => {}
    }
    items(walker, insert.returning.iter().flatten())
}

fn update(walker: &mut dyn Walker, update: &Update) -> Result {
    tables(walker, std::slice::from_ref(&update.table))?;
    assignments(walker, &update.assignments)?;
    match &update.from {
        Some(UpdateTableFromKind::BeforeSet(from) | UpdateTableFromKind::AfterSet(from)) => {
            tables(walker, from)?;
        }
        None => {}
    }
    all(walker, &update.selection)?;
    items(walker, update.returning.iter().flatten())?;
    orders(walker, &update.order_by)?;
    all(walker, &update.limit)
}

fn delete(walker: &mut dyn Walker, delete: &Delete) -> Result {
    let (FromTable::WithFromKeyword(from) | FromTable::WithoutKeyword(from)) = &delete.from;
    tables(walker, from)?;
    tables(walker, delete.using.iter().flatten())?;
    all(walker, &delete.selection)?;
    items(walker, delete.returning.iter().flatten())?;
    orders(walker, &delete.order_by)?;
    all(walker, &delete.limit)
}

fn tables<'a>(
    walker: &mut dyn Walker,
    list: impl IntoIterator<Item = &'a TableWithJoins>,
) -> Result {
    for table in list {
        relation(walker, &table.relation)?;
        for join in &table.joins {
            relation(walker, &join.relation)?;
            match &join.join_operator {
                JoinOperator::Join(constraint)
                | JoinOperator::Inner(constraint)
                | JoinOperator::Left(constraint)
                | JoinOperator::LeftOuter(constraint)
                | JoinOperator::Right(constraint)
                | JoinOperator::RightOuter(constraint)
                | JoinOperator::FullOuter(constraint)
                | JoinOperator::CrossJoin(constraint)
                | JoinOperator::Semi(constraint)
                | JoinOperator::LeftSemi(constraint)
                | JoinOperator::RightSemi(constraint)
                | JoinOperator::Anti(constraint)
                | JoinOperator::LeftAnti(constraint)
                | JoinOperator::RightAnti(constraint)
                | JoinOperator::StraightJoin(constraint) => on(walker, constraint)?,
                JoinOperator::AsOf {
                    match_condition,
                    constraint,
                } => {
                    expression(walker, match_condition)?;
                    on(walker, constraint)?;
                }
                JoinOperator::CrossApply
                | JoinOperator::OuterApply
                | JoinOperator::ArrayJoin
                | JoinOperator::LeftArrayJoin
                | JoinOperator::InnerArrayJoin => {}
            }
        }
    }
    Ok(())
}

fn on(walker: &mut dyn Walker, constraint: &JoinConstraint) -> Result {
    match constraint {
        JoinConstraint::On(condition) => expression(walker, condition),
        JoinConstraint::Using(_)
        | JoinConstraint::UsingAlias(..)
        | JoinConstraint::Natural
        | JoinConstraint::None => Ok(()),
    }
}

fn relation(walker: &mut dyn Walker, factor: &TableFactor) -> Result {
    match factor {
        TableFactor::Table { args, .. } => {
            let given = args.iter().flat_map(|args| &args.args);
            arguments(walker, given)
        }
        TableFactor::Derived { subquery, .. } => query(walker, subquery),
        TableFactor::TableFunction { expr, .. } => expression(walker, expr),
        TableFactor::Function { args, .. } => arguments(walker, args),
        TableFactor::UNNEST { array_exprs, .. } => all(walker, array_exprs),
        TableFactor::JsonTable { json_expr, .. } | TableFactor::OpenJsonTable { json_expr, .. } => {
            expression(walker, json_expr)
        }
        TableFactor::NestedJoin {
            table_with_joins, ..
        } => tables(walker, [&**table_with_joins]),
        // Of databases that Scafra has no driver for.
        _ => Ok(()),
    }
}

fn items<'a>(walker: &mut dyn Walker, list: impl IntoIterator<Item = &'a SelectItem>) -> Result {
    for item in list {
        match item {
            SelectItem::UnnamedExpr(expr)
            | SelectItem::ExprWithAlias { expr, .. }
            | SelectItem::ExprWithAliases { expr, .. } => expression(walker, expr)?,
            SelectItem::QualifiedWildcard(..) | SelectItem::Wildcard(_) => {}
        }
    }
    Ok(())
}

fn assignments(walker: &mut dyn Walker, list: &[Assignment]) -> Result {
    all(walker, list.iter().map(|assignment| &assignment.value))
}

fn orders(walker: &mut dyn Walker, list: &[OrderByExpr]) -> Result {
    all(walker, list.iter().map(|order| &order.expr))
}

fn window(walker: &mut dyn Walker, window: &WindowSpec) -> Result {
    all(walker, &window.partition_by)?;
    orders(walker, &window.order_by)
}

fn arguments<'a>(
    walker: &mut dyn Walker,
    list: impl IntoIterator<Item = &'a FunctionArg>,
) -> Result {
    for argument in list {
        // The name of an argument is not a column.
        let (FunctionArg::Named { arg, .. }
        | FunctionArg::ExprNamed { arg, .. }
        | FunctionArg::Unnamed(arg)) = argument;
        match arg {
            FunctionArgExpr::Expr(expr) => expression(walker, expr)?,
            FunctionArgExpr::QualifiedWildcard(_)
            | FunctionArgExpr::Wildcard
            | FunctionArgExpr::WildcardWithOptions(_) => {}
        }
    }
    Ok(())
}

fn function(walker: &mut dyn Walker, function: &Function) -> Result {
    for part in [&function.parameters, &function.args] {
        match part {
            FunctionArguments::None => {}
            FunctionArguments::Subquery(inner) => query(walker, inner)?,
            FunctionArguments::List(list) => {
                arguments(walker, &list.args)?;
                for clause in &list.clauses {
                    match clause {
                        FunctionArgumentClause::Where(expr)
                        | FunctionArgumentClause::Limit(expr) => expression(walker, expr)?,
                        FunctionArgumentClause::OrderBy(list) => orders(walker, list)?,
                        FunctionArgumentClause::Having(bound) => expression(walker, &bound.1)?,
                        FunctionArgumentClause::IgnoreOrRespectNulls(_)
                        | FunctionArgumentClause::OnOverflow(_)
                        | FunctionArgumentClause::Separator(_)
                        | FunctionArgumentClause::JsonNullClause(_)
                        | FunctionArgumentClause::JsonReturningClause(_) => {}
                    }
                }
            }
        }
    }
    orders(walker, &function.within_group)?;
    all(walker, function.filter.as_deref())?;
    match &function.over {
        Some(WindowType::WindowSpec(window)) => self::window(walker, window),
        Some(WindowType::NamedWindow(_)) | None => Ok(()),
    }
}

fn all<'a>(walker: &mut dyn Walker, list: impl IntoIterator<Item = &'a Expr>) -> Result {
    list.into_iter()
        .try_for_each(|expr| expression(walker, expr))
}

/// Has no `_`, so a new version of `sqlparser` with a new kind of expression
/// does not compile before somebody has looked at it.
fn expression(walker: &mut dyn Walker, expr: &Expr) -> Result {
    walker.expression(expr)?;
    match expr {
        Expr::Identifier(_)
        | Expr::CompoundIdentifier(_)
        | Expr::Value(_)
        | Expr::TypedString(_)
        | Expr::MatchAgainst { .. }
        | Expr::Wildcard(_)
        | Expr::QualifiedWildcard(..)
        // The names in it are its own.
        | Expr::Lambda(_) => Ok(()),
        Expr::IsFalse(expr)
        | Expr::IsNotFalse(expr)
        | Expr::IsTrue(expr)
        | Expr::IsNotTrue(expr)
        | Expr::IsNull(expr)
        | Expr::IsNotNull(expr)
        | Expr::IsUnknown(expr)
        | Expr::IsNotUnknown(expr)
        | Expr::IsJson { expr, .. }
        | Expr::IsNormalized { expr, .. }
        | Expr::UnaryOp { expr, .. }
        | Expr::Cast { expr, .. }
        | Expr::Extract { expr, .. }
        | Expr::Ceil { expr, .. }
        | Expr::Floor { expr, .. }
        | Expr::Collate { expr, .. }
        | Expr::Nested(expr)
        | Expr::Prefixed { value: expr, .. }
        | Expr::Named { expr, .. }
        | Expr::Interval(Interval { value: expr, .. })
        | Expr::OuterJoin(expr)
        | Expr::Prior(expr)
        | Expr::JsonAccess { value: expr, .. } => expression(walker, expr),
        Expr::IsDistinctFrom(left, right)
        | Expr::IsNotDistinctFrom(left, right)
        | Expr::BinaryOp { left, right, .. }
        | Expr::AnyOp { left, right, .. }
        | Expr::AllOp { left, right, .. }
        | Expr::RLike {
            expr: left,
            pattern: right,
            ..
        }
        | Expr::AtTimeZone {
            timestamp: left,
            time_zone: right,
        }
        | Expr::Position {
            expr: left,
            r#in: right,
        } => all(walker, [&**left, &**right]),
        Expr::Between {
            expr, low, high, ..
        } => all(walker, [&**expr, &**low, &**high]),
        Expr::Like {
            expr,
            pattern,
            escape_char,
            ..
        }
        | Expr::ILike {
            expr,
            pattern,
            escape_char,
            ..
        }
        | Expr::SimilarTo {
            expr,
            pattern,
            escape_char,
            ..
        } => {
            all(walker, [&**expr, &**pattern])?;
            all(walker, escape_char.as_deref())
        }
        Expr::In { expr, target, .. } => {
            expression(walker, expr)?;
            match target {
                InTarget::List(list) => all(walker, list),
                InTarget::Subquery(inner) => query(walker, inner),
                InTarget::Unnest(expr) => expression(walker, expr),
                InTarget::Table { args, .. } => arguments(walker, args.iter().flatten()),
            }
        }
        Expr::CompoundFieldAccess { root, access_chain } => {
            expression(walker, root)?;
            for access in access_chain {
                match access {
                    // The name of a field is not a column.
                    AccessExpr::Dot(_) => {}
                    AccessExpr::Subscript(Subscript::Index { index }) => {
                        expression(walker, index)?;
                    }
                    AccessExpr::Subscript(Subscript::Slice {
                        lower_bound,
                        upper_bound,
                        stride,
                    }) => {
                        all(walker, lower_bound)?;
                        all(walker, upper_bound)?;
                        all(walker, stride)?;
                    }
                }
            }
            Ok(())
        }
        Expr::Convert { expr, styles, .. } => {
            expression(walker, expr)?;
            all(walker, styles)
        }
        Expr::Substring {
            expr,
            substring_from,
            substring_for,
            ..
        } => {
            expression(walker, expr)?;
            all(walker, substring_from.as_deref())?;
            all(walker, substring_for.as_deref())
        }
        Expr::Trim {
            trim_what,
            expr,
            trim_characters,
            ..
        } => {
            all(walker, trim_what.as_deref())?;
            expression(walker, expr)?;
            all(walker, trim_characters.iter().flatten())
        }
        Expr::Overlay {
            expr,
            overlay_what,
            overlay_from,
            overlay_for,
        } => {
            all(walker, [&**expr, &**overlay_what, &**overlay_from])?;
            all(walker, overlay_for.as_deref())
        }
        Expr::Function(inner) => function(walker, inner),
        Expr::Case {
            operand,
            conditions,
            else_result,
            ..
        } => {
            all(walker, operand.as_deref())?;
            for when in conditions {
                all(walker, [&when.condition, &when.result])?;
            }
            all(walker, else_result.as_deref())
        }
        Expr::Exists { subquery, .. } => query(walker, subquery),
        Expr::Subquery(inner) => query(walker, inner),
        Expr::GroupingSets(sets) | Expr::Cube(sets) | Expr::Rollup(sets) => {
            all(walker, sets.iter().flatten())
        }
        Expr::Tuple(list)
        | Expr::Struct { values: list, .. }
        | Expr::Array(Array { elem: list, .. }) => all(walker, list),
        Expr::Dictionary(fields) => all(walker, fields.iter().map(|field| &*field.value)),
        Expr::Map(map) => map
            .entries
            .iter()
            .try_for_each(|entry| all(walker, [&*entry.key, &*entry.value])),
        Expr::MemberOf(member) => all(walker, [&*member.value, &*member.array]),
    }
}
