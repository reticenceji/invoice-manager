//! 设置（餐标 / bootstrap / 类别 / 凭据类型 / 类别模板）的数据访问测试。
//! 移植自 Node 版 `tests/db.test.mjs` 的「初始化」「凭据类型与类别模板」两个用例，并补充餐标设置用例。

mod common;

use serde_json::{Value, json};

fn assert_err_contains<T: std::fmt::Debug>(
    result: invoice_manager::error::AppResult<T>,
    needle: &str,
) {
    let err = result.expect_err(&format!("预期报错包含「{needle}」"));
    assert!(
        err.message.contains(needle),
        "实际错误信息「{}」未包含「{}」",
        err.message,
        needle
    );
}

#[test]
fn bootstrap_builtin_categories_credential_types_and_templates() {
    // 对应 tests/db.test.mjs：初始化：内置类别、凭据类型和类别模板
    let t = common::TempDb::default("bootstrap");
    let boot = t.repo().get_bootstrap().unwrap();

    let categories = boot["categories"].as_array().unwrap();
    let credential_types = boot["credentialTypes"].as_array().unwrap();
    assert_eq!(categories.len(), 8);
    assert_eq!(credential_types.len(), 7);

    let taxi = categories
        .iter()
        .find(|category| category["name"] == "打车")
        .unwrap();
    let taxi_reqs = taxi["requirements"].as_array().unwrap();
    let taxi_req_names: Vec<&str> = taxi_reqs
        .iter()
        .map(|req| req["credentialName"].as_str().unwrap())
        .collect();
    assert_eq!(taxi_req_names, vec!["行程单", "付款记录", "发票"]);
    assert!(taxi_reqs.iter().all(|req| req["required"] == Value::Bool(true)));

    let hotel = categories
        .iter()
        .find(|category| category["name"] == "住宿")
        .unwrap();
    let hotel_bill = hotel["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|req| req["credentialName"] == "酒店水单")
        .unwrap();
    assert_eq!(hotel_bill["required"], Value::Bool(false));

    assert!(boot["dataFile"]
        .as_str()
        .unwrap()
        .ends_with("invoice-manager.db"));
}

#[test]
fn credential_types_and_category_templates_crud_and_ref_protection() {
    // 对应 tests/db.test.mjs：凭据类型与类别模板：增删改与引用保护
    let t = common::TempDb::default("cred-template");
    let repo = t.repo();

    assert_err_contains(repo.delete_credential_type("ct_invoice"), "无法删除");

    let custom = repo
        .create_credential_type(&json!({ "name": "电子签收单" }))
        .unwrap();
    assert_eq!(custom["name"], "电子签收单");
    let custom_id = custom["id"].as_str().unwrap();

    assert_err_contains(
        repo.create_credential_type(&json!({ "name": "电子签收单" })),
        "已存在",
    );

    repo.update_credential_type(custom_id, &json!({ "name": "签收单" }))
        .unwrap();
    let boot = repo.get_bootstrap().unwrap();
    let updated = boot["credentialTypes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ct| ct["id"] == custom_id)
        .unwrap();
    assert_eq!(updated["name"], "签收单");

    repo.delete_credential_type(custom_id).unwrap();
    let boot = repo.get_bootstrap().unwrap();
    assert!(!boot["credentialTypes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|ct| ct["id"] == custom_id));

    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();

    repo.set_category_requirements(
        "cat_food",
        &[
            json!({ "credential_type_id": "ct_invoice", "required": true }),
            json!({ "credential_type_id": "ct_approval", "required": false }),
        ],
    )
    .unwrap();

    let item = repo
        .create_item(
            project_id,
            &json!({
                "title": "工作餐",
                "category_id": "cat_food",
                "expense_date": "2026-11-11",
            }),
        )
        .unwrap();
    let req_pairs: Vec<(&str, bool)> = item["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|req| {
            (
                req["credentialName"].as_str().unwrap(),
                req["required"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(req_pairs, vec![("发票", true), ("审批单", false)]);

    let boot = repo.get_bootstrap().unwrap();
    let food = boot["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|category| category["id"] == "cat_food")
        .unwrap();
    assert_eq!(food["requirements"].as_array().unwrap().len(), 2);
}

#[test]
fn meal_settings_get_and_update_validation() {
    // 覆盖 get_meal_settings / update_meal_rate：合法值与非法值报错
    let t = common::TempDb::default("meal-settings");
    let repo = t.repo();

    // 默认 100 元（10000 分）
    assert_eq!(repo.get_meal_settings().unwrap()["mealRateCents"], 10000);

    // 合法值生效（含 0 表示不计餐补、两位小数）
    assert_eq!(
        repo.update_meal_rate(&json!(85.5)).unwrap()["mealRateCents"],
        8550
    );
    assert_eq!(repo.get_meal_settings().unwrap()["mealRateCents"], 8550);
    assert_eq!(
        repo.update_meal_rate(&json!(0)).unwrap()["mealRateCents"],
        0
    );
    assert_eq!(repo.get_meal_settings().unwrap()["mealRateCents"], 0);

    // 非法值：空值、非数字、负数、超过两位小数
    assert_err_contains(repo.update_meal_rate(&Value::Null), "每日餐标不能为空");
    assert_err_contains(repo.update_meal_rate(&json!("")), "每日餐标不能为空");
    assert_err_contains(repo.update_meal_rate(&json!("abc")), "每日餐标格式不正确");
    assert_err_contains(repo.update_meal_rate(&json!(-10)), "每日餐标格式不正确");
    assert_err_contains(repo.update_meal_rate(&json!("12.345")), "每日餐标格式不正确");
}
