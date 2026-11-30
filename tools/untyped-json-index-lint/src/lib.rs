#![feature(rustc_private)]

extern crate rustc_ast;
extern crate rustc_errors;
extern crate rustc_hir;
extern crate rustc_middle;

use rustc_ast::LitKind;
use rustc_hir::{Expr, ExprKind};
use rustc_lint::{LateContext, LateLintPass, LintContext};
use rustc_middle::ty;

dylint_linting::declare_late_lint! {
    /// ### What it does
    ///
    /// Reports reading a `serde_json::Value` by a string literal, as in `status["state"]`.
    ///
    /// ### Why is this bad?
    ///
    /// A misspelled or renamed key reads as `Null`, which the code then treats as absent.
    /// Deserializing the value into a struct names each key once.
    ///
    /// Writes such as `value["key"] = json!(1)` are not reported, nor is test code. The lint
    /// is allowed by default; a module opts in with
    /// `#![cfg_attr(dylint_lib = "untyped_json_index_lint", deny(untyped_json_index))]`.
    pub UNTYPED_JSON_INDEX,
    Allow,
    "reading a `serde_json::Value` by a string key"
}

impl<'tcx> LateLintPass<'tcx> for UntypedJsonIndex {
    fn check_expr(&mut self, cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>) {
        if cx.sess().opts.test {
            return;
        }
        let ExprKind::Index(base, index, _) = expr.kind else {
            return;
        };
        let ExprKind::Lit(literal) = index.kind else {
            return;
        };
        if !matches!(literal.node, LitKind::Str(..)) {
            return;
        }
        let typeck = cx.typeck_results();
        let ty::Adt(adt, _) = typeck.expr_ty_adjusted(base).peel_refs().kind() else {
            return;
        };
        let path = cx.get_def_path(adt.did());
        if path
            .iter()
            .map(|segment| segment.as_str())
            .ne(["serde_json", "value", "Value"])
        {
            return;
        }
        // A place that is written, assigned or borrowed mutably resolves to `IndexMut`.
        let written = typeck
            .type_dependent_def_id(expr.hir_id)
            .and_then(|method| cx.tcx.trait_of_assoc(method))
            .is_some_and(|tr| Some(tr) == cx.tcx.lang_items().index_mut_trait());
        if written {
            return;
        }
        let decorate = rustc_errors::DiagDecorator(|diag| {
            diag.primary_message("reading a `serde_json::Value` by a string key");
            diag.help("deserialize it into a struct that names the field, as `src/engine/monitor/typed.rs` does");
        });
        cx.emit_span_lint(UNTYPED_JSON_INDEX, expr.span, decorate);
    }
}

#[test]
fn ui() {
    dylint_testing::ui_test_examples(env!("CARGO_PKG_NAME"));
}
