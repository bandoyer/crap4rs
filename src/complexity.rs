//! Extracts every function and computes its cyclomatic complexity. Decisions
//! in closures fold into their function; nested fns receive their own score.

use proc_macro2::Span;
use quote::ToTokens;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodInfo {
    pub file: String,
    pub name: String,
    pub start_line: u32,
    pub end_line: u32,
    pub complexity: u32,
}

/// Every scored function in one source file. A file that does not parse as
/// Rust is the caller's problem to report; nothing here is scored blind.
pub fn analyze(file: &str, source: &str) -> Result<Vec<MethodInfo>, syn::Error> {
    let ast = syn::parse_file(source)?;
    let mut collector = Collector {
        file,
        namespace: Vec::new(),
        methods: Vec::new(),
    };
    collector.visit_file(&ast);
    Ok(collector.methods)
}

pub fn complexity(block: &syn::Block) -> u32 {
    let mut counter = DecisionCounter { decisions: 0 };
    counter.visit_block(block);
    1 + counter.decisions
}

/// Counts decision points: `if` (including `if let` and each `else if`),
/// `while`/`while let`, `for`, `&&`, `||`, `?`, `let ... else`, and match
/// arms — a catch-all arm (`_` or a bare binding) is the `else` of a match
/// and does not count, but a guard always does. Items nested inside the
/// body (fns, impls) are scored separately, and macro bodies are opaque.
struct DecisionCounter {
    decisions: u32,
}

impl<'ast> Visit<'ast> for DecisionCounter {
    fn visit_item(&mut self, _node: &'ast syn::Item) {}

    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        self.decisions += 1;
        visit::visit_expr_if(self, node);
    }

    fn visit_expr_while(&mut self, node: &'ast syn::ExprWhile) {
        self.decisions += 1;
        visit::visit_expr_while(self, node);
    }

    fn visit_expr_for_loop(&mut self, node: &'ast syn::ExprForLoop) {
        self.decisions += 1;
        visit::visit_expr_for_loop(self, node);
    }

    fn visit_expr_try(&mut self, node: &'ast syn::ExprTry) {
        self.decisions += 1;
        visit::visit_expr_try(self, node);
    }

    fn visit_expr_binary(&mut self, node: &'ast syn::ExprBinary) {
        if matches!(node.op, syn::BinOp::And(_) | syn::BinOp::Or(_)) {
            self.decisions += 1;
        }
        visit::visit_expr_binary(self, node);
    }

    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        if !catch_all_pattern(&node.pat) {
            self.decisions += 1;
        }
        if node.guard.is_some() {
            self.decisions += 1;
        }
        visit::visit_arm(self, node);
    }

    fn visit_local(&mut self, node: &'ast syn::Local) {
        if node
            .init
            .as_ref()
            .is_some_and(|init| init.diverge.is_some())
        {
            self.decisions += 1;
        }
        visit::visit_local(self, node);
    }
}

/// `_` and bare snake_case bindings match anything; a bare CamelCase ident is
/// by convention a unit variant (`None =>`), which is a real decision.
fn catch_all_pattern(pat: &syn::Pat) -> bool {
    match pat {
        syn::Pat::Wild(_) => true,
        syn::Pat::Ident(ident) => {
            ident.subpat.is_none()
                && !ident
                    .ident
                    .to_string()
                    .starts_with(|c: char| c.is_uppercase())
        }
        _ => false,
    }
}

/// Walks namespace-bearing items while retaining the lexical context needed
/// to qualify method names: inline modules, impl blocks, and traits.
struct Collector<'a> {
    file: &'a str,
    namespace: Vec<String>,
    methods: Vec<MethodInfo>,
}

impl Collector<'_> {
    fn record(&mut self, name: &str, span: Span, block: &syn::Block) {
        self.methods.push(MethodInfo {
            file: self.file.to_string(),
            name: self.qualified_name(name),
            start_line: span.start().line as u32,
            end_line: span.end().line as u32,
            complexity: complexity(block),
        });
    }

    fn qualified_name(&self, name: &str) -> String {
        if self.namespace.is_empty() {
            name.to_string()
        } else {
            format!("{}::{}", self.namespace.join("::"), name)
        }
    }

    fn scoped<F: FnOnce(&mut Self)>(&mut self, segment: String, walk: F) {
        self.namespace.push(segment);
        walk(self);
        self.namespace.pop();
    }
}

impl<'ast> Visit<'ast> for Collector<'_> {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        self.scoped(node.ident.to_string(), |walker| {
            visit::visit_item_mod(walker, node);
        });
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        self.scoped(impl_segment(node), |walker| {
            visit::visit_item_impl(walker, node);
        });
    }

    fn visit_item_trait(&mut self, node: &'ast syn::ItemTrait) {
        self.scoped(node.ident.to_string(), |walker| {
            visit::visit_item_trait(walker, node);
        });
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        self.record(&node.sig.ident.to_string(), node.span(), &node.block);
        visit::visit_item_fn(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        self.record(&node.sig.ident.to_string(), node.span(), &node.block);
        visit::visit_impl_item_fn(self, node);
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        if let Some(block) = &node.default {
            self.record(&node.sig.ident.to_string(), node.span(), block);
        }
        visit::visit_trait_item_fn(self, node);
    }
}

fn impl_segment(node: &syn::ItemImpl) -> String {
    let self_ty = type_string(node.self_ty.to_token_stream());
    match &node.trait_ {
        Some((_, path, _)) => {
            format!("<{} as {}>", self_ty, type_string(path.to_token_stream()))
        }
        None => self_ty,
    }
}

/// Token streams print with spaces between every token ("Foo < 'a >"); drop
/// the spaces that touch punctuation so type names read as written.
fn type_string(tokens: proc_macro2::TokenStream) -> String {
    let mut out = String::new();
    for ch in tokens.to_string().chars() {
        if ch == ' '
            && out
                .chars()
                .last()
                .is_some_and(|prev| !prev.is_alphanumeric() && prev != '_')
        {
            continue;
        }
        out.push(ch);
    }
    out.replace(" <", "<")
        .replace(" >", ">")
        .replace(" ,", ",")
        .replace(" ::", "::")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze_source(source: &str) -> Vec<MethodInfo> {
        analyze("test.rs", source).unwrap()
    }

    fn one(source: &str) -> MethodInfo {
        let methods = analyze_source(source);
        assert_eq!(methods.len(), 1, "expected one method in {source}");
        methods.into_iter().next().unwrap()
    }

    #[test]
    fn straight_line_function_scores_one() {
        let method = one("fn f() { let x = 1; }");
        assert_eq!(method.name, "f");
        assert_eq!(method.complexity, 1);
        assert_eq!((method.start_line, method.end_line), (1, 1));
    }

    #[test]
    fn counts_branches_loops_and_boolean_operators() {
        let method = one("fn f(a: bool, b: bool) {\n\
             if a && b { }\n\
             while a || b { break; }\n\
             for _ in 0..2 { }\n\
             }");
        assert_eq!(method.complexity, 1 + 2 + 2 + 1);
    }

    #[test]
    fn counts_try_operator_and_let_else() {
        let method = one("fn f(x: Option<i32>) -> Option<i32> {\n\
             let Some(v) = x else { return None; };\n\
             let w = x?;\n\
             Some(v + w)\n\
             }");
        assert_eq!(method.complexity, 3);
    }

    #[test]
    fn match_arms_count_except_the_catch_all() {
        let method = one("fn f(x: Option<i32>) -> i32 {\n\
             match x {\n\
             Some(0) => 0,\n\
             Some(n) if n > 1 => n,\n\
             Some(n) => n,\n\
             _ => -1,\n\
             }\n\
             }");
        // Some(0) +1, Some(n) with guard +2, bare Some(n) +1, `_` +0; the
        // guard's n > 1 comparison adds nothing.
        assert_eq!(method.complexity, 5);
    }

    #[test]
    fn closures_fold_into_their_function() {
        let method = one("fn f(v: Vec<i32>) -> Vec<i32> {\n\
             v.into_iter().filter(|x| *x > 0 && *x < 9).collect()\n\
             }");
        assert_eq!(method.name, "f");
        assert_eq!(method.complexity, 2);
    }

    #[test]
    fn nested_fns_score_separately() {
        let methods = analyze_source(
            "fn outer() {\n\
             fn inner(a: bool) { if a { } }\n\
             inner(true);\n\
             }",
        );
        let by_name: Vec<(&str, u32)> = methods
            .iter()
            .map(|m| (m.name.as_str(), m.complexity))
            .collect();
        assert!(by_name.contains(&("outer", 1)));
        assert!(by_name.contains(&("inner", 2)));
    }

    #[test]
    fn qualifies_names_through_mods_impls_and_traits() {
        let methods = analyze_source(
            "mod outer {\n\
             pub struct S;\n\
             impl S { pub fn m(&self) { } }\n\
             impl std::fmt::Debug for S {\n\
             fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { Ok(()) }\n\
             }\n\
             pub trait T { fn d(&self) -> bool { true } }\n\
             }",
        );
        let names: Vec<&str> = methods.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "outer::S::m",
                "outer::<S as std::fmt::Debug>::fmt",
                "outer::T::d"
            ]
        );
    }

    #[test]
    fn unit_variant_arms_count_but_bare_bindings_do_not() {
        let method = one("fn f(x: Option<i32>) -> i32 {\n\
             match x {\n\
             None => 0,\n\
             other => other.unwrap(),\n\
             }\n\
             }");
        assert_eq!(method.complexity, 2);
    }

    #[test]
    fn trait_signatures_without_bodies_are_not_scored() {
        assert!(analyze_source("trait T { fn f(&self); }").is_empty());
    }

    #[test]
    fn invalid_rust_is_an_error() {
        assert!(analyze("bad.rs", "fn f( {").is_err());
    }
}
