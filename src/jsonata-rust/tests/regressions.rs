use async_jsonata_rust::Parser;

#[test]
fn bug_0001_trailing_operator_reports_error() {
    let err = Parser::new()
        .parse("1+")
        .expect_err("parser should reject trailing operator");
    assert_eq!(err.code(), "S0207");
}

#[test]
fn bug_0002_parent_selector_is_rejected_postprocess() {
    let err = Parser::new()
        .parse("%")
        .expect_err("standalone parent selector should fail");
    assert_eq!(err.code(), "S0217");
}

#[test]
fn bug_0003_recover_mode_emits_errors_array() {
    let expr = Parser::new()
        .with_recover(true)
        .parse("1+")
        .expect("recover parser should return AST");
    assert!(expr.ast().get("errors").is_some());
}

#[test]
fn parser_modes_produce_identical_valid_trees() {
    for source in [
        "Account.Order[0].Product[0].Description = Account.Order[1].Product[0].Description",
        "1 + 2 * 3 - 4 / 2",
        "($x := 1; $x ?? 2)",
        "($x := 1; $x ? $x + 1 : 0)",
        "[1,2,3] ~> $sum()",
    ] {
        let normal = Parser::new().parse(source).expect("valid expression");
        let recovered = Parser::new()
            .with_recover(true)
            .parse(source)
            .expect("valid recover expression");
        assert_eq!(normal.ast(), recovered.ast(), "{source}");
    }
}

#[test]
fn recovery_preserves_lhs_of_invalid_assignment() {
    let source = "Account.Order[0] := 1";
    let error = Parser::new().parse(source).expect_err("invalid assignment");
    assert_eq!(error.code(), "S0212");
    let recovered = Parser::new()
        .with_recover(true)
        .parse(source)
        .expect("recover invalid assignment");
    let mut ast = recovered.ast().clone();
    let errors = ast
        .as_object_mut()
        .expect("AST object")
        .remove("errors")
        .expect("recovery diagnostics");
    assert_eq!(errors[0]["code"], "S0212");
    assert_eq!(errors[0]["position"], 8);
    assert_eq!(errors[0]["token"], ".");
    let lhs = Parser::new().parse("Account.Order[0]").expect("valid lhs");
    assert_eq!(&ast, lhs.ast());
}
