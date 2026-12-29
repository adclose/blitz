/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The `if()` arbitrary substitution function.
//! https://drafts.csswg.org/css-values-5/#if-notation

use super::{
    ArbitraryDeclarationValue, AttrTaint, ReferenceFlags, Substitution, SubstitutionParserContext,
    SubstitutionReplacementContext,
};
use crate::custom_properties::{Name, VariableValue, parse_name};
use crate::derives::*;
use crate::parser::{Parse, ParserContext};
use crate::queries::boolean_expression::{BooleanExpr, Operator};
use crate::queries::style::{StyleQuery, StyleQueryScope, StyleQueryTest};
use crate::media_queries::{MediaCondition, MediaConditionTest};
use crate::queries::boolean_expression::BooleanExprTest;
use crate::queries::QueryFeatureExpression;
use crate::queries::feature_expression::FeatureType;
use crate::stylesheets::supports_rule::{SupportsCondition, parse_condition_or_declaration};
use crate::stylesheets::{CssRuleType, CustomMediaEvaluator, Origin};
use cssparser::{Delimiter, Parser, Token};
use selectors::kleene_value::KleeneValue;
use crate::values::specified::ViewportVariant;
use std::borrow::Cow;
use style_traits::{ParseError, ParsingMode, StyleParseErrorKind};

/// `<if-condition> : <declaration-value>?`
#[derive(Clone, Debug, MallocSizeOf, PartialEq, ToShmem)]
struct IfBranch {
    condition: ArbitraryDeclarationValue,
    /// The custom properties whose names are in the condition
    names: Vec<Name>,
    /// `None` if it is empty.
    value: Option<ArbitraryDeclarationValue>,
}

impl IfBranch {
    /// Whether an attribute can have an effect on the condition
    fn is_attr_tainted(&self, context: &SubstitutionReplacementContext) -> bool {
        let flags = self.condition.references.flags;
        flags.contains(ReferenceFlags::ATTR)
            || self.names.iter().any(|name| {
                let registration = context.stylist.get_custom_property_registration(name);
                let custom_properties = &context.substitution_functions.custom_properties;
                let value = custom_properties.get(registration, name);
                value.is_some_and(|value| value.attr_tainted)
            })
    }
}

/// The data specific to an `if()`.
#[derive(Clone, Debug, MallocSizeOf, PartialEq, ToShmem)]
pub struct IfFunction {
    branches: Vec<IfBranch>,
}

/// What a condition is made of
enum IfTest {
    Style(StyleQuery),
    Media(MediaCondition),
    Supports(SupportsCondition),
}

impl Parse for IfTest {
    fn parse(context: &ParserContext, input: &mut Parser) -> Result<Self, ParseError> {
        let Token::Function(ref name) = *input.next()? else {
            return Err(ParseError::unexpected_token());
        };
        let name = name.clone();
        input.parse_nested_block(|input| {
            Ok(cssparser::match_ignore_ascii_case! { &name,
                "style" => Self::Style(StyleQuery::parse_top_level(context, input)?),
                "media" => {
                    let feature = input.try_parse(|input| {
                        let feature = QueryFeatureExpression::parse_in_parenthesis_block(
                            context,
                            input,
                            FeatureType::Media,
                        )?;
                        input.expect_exhausted()?;
                        Ok::<_, ParseError>(feature)
                    });
                    Self::Media(match feature {
                        Ok(feature) => BooleanExpr::Test(MediaConditionTest::Feature(feature)),
                        Err(_) => MediaCondition::parse(context, input)?,
                    })
                },
                "supports" => Self::Supports(parse_condition_or_declaration(input)?),
                _ => return Err(ParseError::unexpected_token()),
            })
        })
    }
}

impl BooleanExprTest for IfTest {
    fn evaluate(
        &self,
        _: &crate::values::computed::Context,
        _: &mut CustomMediaEvaluator,
        _: &mut crate::dom::AttributeTracker,
    ) -> KleeneValue {
        debug_assert!(false, "This needs the custom properties of the element");
        KleeneValue::Unknown
    }
}

/// Adds the names of the custom properties in the condition.
fn collect_names(input: &mut Parser, names: &mut Vec<Name>) {
    while let Ok(token) = input.next() {
        match token {
            Token::Ident(ident) => {
                if let Ok(name) = parse_name(ident) {
                    let name = Name::from(name);
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            },
            Token::Function(_)
            | Token::ParenthesisBlock
            | Token::SquareBracketBlock
            | Token::CurlyBracketBlock => {
                let _ = input.parse_nested_block(|input| -> Result<(), ParseError> {
                    collect_names(input, names);
                    Ok(())
                });
            },
            _ => {},
        }
    }
}

impl IfFunction {
    /// Parses `if( [ <if-branch> ; ]* <if-branch> ;? )`.
    pub fn parse(
        input: &mut Parser,
        context: &mut SubstitutionParserContext,
    ) -> Result<Self, ParseError> {
        let error = || ParseError::custom(StyleParseErrorKind::UnspecifiedError);
        let mut branches = Vec::new();
        loop {
            input.skip_whitespace();
            if input.is_exhausted() {
                break;
            }
            let start = input.position();
            let condition = ArbitraryDeclarationValue::parse_until_colon(input, context)?;
            let css = input.slice_from(start);
            if condition.is_empty() || css.trim().is_empty() {
                return Err(error());
            }
            let mut names = Vec::new();
            collect_names(&mut Parser::new(css), &mut names);
            input.expect_colon()?;
            input.skip_whitespace();
            let value = ArbitraryDeclarationValue::parse_internal(input, context, Delimiter::None)?;
            branches.push(IfBranch {
                condition,
                names,
                value: (!value.is_empty()).then_some(value),
            });
            if input.try_parse(|input| input.expect_semicolon()).is_err() {
                input.expect_exhausted()?;
                break;
            }
        }
        if branches.is_empty() {
            return Err(error());
        }
        Ok(Self { branches })
    }

    /// Replaces the function with the value of the first branch whose condition is true.
    /// https://drafts.csswg.org/css-values-5/#if-notation
    pub fn replace<'a>(
        &'a self,
        source: &'a VariableValue,
        context: &mut SubstitutionReplacementContext<'a, '_, '_, '_>,
    ) -> Result<Substitution<'a>, ()> {
        let index = (0..self.branches.len())
            .find(|index| self.matches(*index, source, context))
            .ok_or(())?;
        let mut substitution = match &self.branches[index].value {
            Some(value) => context.substitute_declaration_value(value, source)?,
            None => Substitution::default(),
        };
        // Which value it is says something about the attributes in the conditions.
        substitution.attr_tainted |= self.branches[..=index]
            .iter()
            .any(|branch| branch.is_attr_tainted(context));
        Ok(substitution)
    }

    /// The number of conditions
    pub fn len(&self) -> usize {
        self.branches.len()
    }

    /// The condition with this index, and the custom properties that are named in it
    pub fn condition(&self, index: usize) -> (&ArbitraryDeclarationValue, &[Name]) {
        let branch = &self.branches[index];
        (&branch.condition, &branch.names)
    }

    /// The value for the condition with this index, if it isn't empty
    pub fn value(&self, index: usize) -> Option<&ArbitraryDeclarationValue> {
        self.branches[index].value.as_ref()
    }

    /// Whether the condition with this index is true
    pub fn matches<'a>(
        &'a self,
        index: usize,
        source: &'a VariableValue,
        context: &mut SubstitutionReplacementContext<'a, '_, '_, '_>,
    ) -> bool {
        let condition = &self.branches[index].condition;
        let css = &source.css[condition.start.get()..condition.end.get()];
        matches_css(css, source, context) == KleeneValue::True
    }

    /// Calls `f` for each arbitrary declaration value nested in the function.
    pub fn for_each_unparsed_value<F>(&self, mut f: F)
    where
        F: FnMut(&ArbitraryDeclarationValue),
    {
        for branch in &self.branches {
            f(&branch.condition);
            if let Some(value) = &branch.value {
                f(value);
            }
        }
    }
}

fn parser_context<'a>(source: &'a VariableValue) -> ParserContext<'a> {
    ParserContext::new(
        Origin::Author,
        &source.url_data,
        Some(CssRuleType::Style),
        ParsingMode::DEFAULT,
        crate::context::QuirksMode::NoQuirks,
        /* namespaces = */ Default::default(),
        /* error_reporter = */ None,
        /* use_counters = */ None,
        AttrTaint::default(),
    )
}

fn matches_css(
    css: &str,
    source: &VariableValue,
    context: &mut SubstitutionReplacementContext,
) -> KleeneValue {
    if css.trim().eq_ignore_ascii_case("else") {
        return KleeneValue::True;
    }
    let parser_context = parser_context(source);
    let condition = Parser::new(css)
        .parse_entirely(|input| BooleanExpr::<IfTest>::parse(&parser_context, input));
    match condition {
        Ok(condition) => evaluate(&condition, source, context, &mut evaluate_test, &mut matches_css),
        Err(_) => KleeneValue::Unknown,
    }
}

type Matches = dyn FnMut(&str, &VariableValue, &mut SubstitutionReplacementContext) -> KleeneValue;

/// Evaluates a combination of tests with the custom properties of the element.
fn evaluate<T>(
    expr: &BooleanExpr<T>,
    source: &VariableValue,
    context: &mut SubstitutionReplacementContext,
    test: &mut dyn FnMut(&T, &VariableValue, &mut SubstitutionReplacementContext) -> KleeneValue,
    reparse: &mut Matches,
) -> KleeneValue {
    match expr {
        BooleanExpr::Test(it) => test(it, source, context),
        BooleanExpr::Not(expr) => !evaluate(expr, source, context, test, reparse),
        BooleanExpr::InParens(expr) => evaluate(expr, source, context, test, reparse),
        BooleanExpr::Operation(exprs, operator) => {
            let exprs = exprs.iter();
            let mut evaluate = |expr: &BooleanExpr<T>| evaluate(expr, source, context, test, reparse);
            match operator {
                Operator::And => KleeneValue::any_false(exprs, |expr| evaluate(expr)),
                Operator::Or => KleeneValue::any(exprs, |expr| evaluate(expr)),
            }
        },
        BooleanExpr::GeneralEnclosed(_) => KleeneValue::Unknown,
        // It has other functions in it, which can only be replaced now.
        BooleanExpr::Unparsed(value) => match substitute(value, context) {
            Some(css) if css != value.css => reparse(&css, source, context),
            _ => KleeneValue::Unknown,
        },
    }
}

fn substitute(
    value: &VariableValue,
    context: &mut SubstitutionReplacementContext,
) -> Option<String> {
    super::substitute(
        value,
        /* property_id */ None,
        context.substitution_functions,
        context.stylist,
        context.computed_context,
        context.attribute_tracker,
    )
    .ok()
    .map(|result| Cow::into_owned(result.css))
}

fn evaluate_test(
    test: &IfTest,
    source: &VariableValue,
    context: &mut SubstitutionReplacementContext,
) -> KleeneValue {
    match test {
        IfTest::Style(query) => evaluate_style(query, source, context),
        IfTest::Media(condition) => {
            // The style has to be computed again if the size changes.
            context
                .computed_context
                .viewport_size_for_viewport_unit_resolution(ViewportVariant::UADefault);
            condition.evaluate(
                context.computed_context,
                &mut CustomMediaEvaluator::none(),
                context.attribute_tracker,
            )
        },
        IfTest::Supports(condition) => condition.eval(&mut parser_context(source)).into(),
    }
}

fn evaluate_style(
    query: &StyleQuery,
    source: &VariableValue,
    context: &mut SubstitutionReplacementContext,
) -> KleeneValue {
    let mut test = |test: &StyleQueryTest,
                    _: &VariableValue,
                    context: &mut SubstitutionReplacementContext| {
        let scope = StyleQueryScope::of_element(
            context.substitution_functions,
            context.computed_context,
        );
        test.matches(&scope, context.computed_context, context.attribute_tracker)
    };
    let mut reparse =
        |css: &str, source: &VariableValue, context: &mut SubstitutionReplacementContext| {
            let parser_context = parser_context(source);
            let query = Parser::new(css)
                .parse_entirely(|input| StyleQuery::parse_top_level(&parser_context, input));
            match query {
                Ok(query) => evaluate_style(&query, source, context),
                Err(_) => KleeneValue::Unknown,
            }
        };
    evaluate(query, source, context, &mut test, &mut reparse)
}
