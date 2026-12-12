//! 报销分类与汇总的数据访问测试。移植自 Node 版 `tests/reimburse.test.mjs` 第 38–304 行。

mod common;

use std::collections::HashMap;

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
fn init_builtin_reimburse_categories() {
    // 对应 tests/reimburse.test.mjs：初始化：内置报销分类（城市间交通费为统称，不单列）
    let t = common::TempDb::default("reimburse-init");
    let boot = t.repo().get_bootstrap().unwrap();
    let categories = boot["reimbursementCategories"].as_array().unwrap();
    let pairs: Vec<String> = categories
        .iter()
        .map(|rc| {
            format!(
                "{}:{}",
                rc["name"].as_str().unwrap(),
                rc["countMode"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        pairs,
        vec![
            "车、船票:count",
            "飞机票:count",
            "保险费/退票费:count",
            "市内交通费:count",
            "行李托运费:count",
            "住宿费:days",
        ]
    );
    assert!(categories.iter().all(|rc| rc["builtin"] == Value::Bool(true)));
}

#[test]
fn auto_classify_item_by_category_and_keywords() {
    // 对应 tests/reimburse.test.mjs：条目自动归类：按类别与标题/商户关键词
    let t = common::TempDb::default("reimburse-auto");
    let repo = t.repo();
    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();

    let create = |extra: Value| {
        let mut data = json!({ "expense_date": "2026-11-10" });
        if let (Some(base), Some(obj)) = (data.as_object_mut(), extra.as_object()) {
            for (k, v) in obj {
                base.insert(k.clone(), v.clone());
            }
        }
        repo.create_item(project_id, &data).unwrap()
    };

    assert_eq!(
        create(json!({ "title": "打车去紫金港", "category_id": "cat_taxi" }))["reimburseCategoryName"],
        "市内交通费"
    );
    assert_eq!(
        create(json!({ "title": "高铁无锡-杭州", "category_id": "cat_train_plane" }))["reimburseCategoryName"],
        "车、船票"
    );
    assert_eq!(
        create(json!({ "title": "去程机票", "payee": "中国国航", "category_id": "cat_train_plane" }))
            ["reimburseCategoryName"],
        "飞机票"
    );
    assert_eq!(
        create(json!({ "title": "航班改签手续费", "category_id": "cat_train_plane" }))["reimburseCategoryName"],
        "保险费/退票费"
    );
    assert_eq!(
        create(json!({ "title": "行李托运", "category_id": "cat_other" }))["reimburseCategoryName"],
        "行李托运费"
    );
    assert_eq!(
        create(json!({ "title": "汉庭住宿", "category_id": "cat_hotel" }))["reimburseCategoryName"],
        "住宿费"
    );
    assert_eq!(
        create(json!({ "title": "会议餐费", "category_id": "cat_food" }))["reimburseCategoryName"],
        Value::Null
    );
}


#[test]
fn reimburse_summary_counts_nights_unclassified_and_totals() {
    // 对应 tests/reimburse.test.mjs：报销汇总：分类统计、天数、未分类与合计
    let t = common::TempDb::default("reimburse-summary");
    let repo = t.repo();
    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();

    let create = |extra: Value| {
        let mut data = json!({ "expense_date": "2026-11-10" });
        if let (Some(base), Some(obj)) = (data.as_object_mut(), extra.as_object()) {
            for (k, v) in obj {
                base.insert(k.clone(), v.clone());
            }
        }
        repo.create_item(project_id, &data).unwrap()
    };

    create(json!({ "title": "打车去紫金港", "category_id": "cat_taxi", "amount": "35.5" }));
    create(json!({ "title": "高铁", "category_id": "cat_train_plane", "amount": "120" }));
    create(json!({ "title": "机票", "category_id": "cat_train_plane", "amount": "800" }));
    create(json!({ "title": "汉庭住宿", "category_id": "cat_hotel", "amount": "400", "nights": 2 }));
    create(json!({ "title": "汉庭住宿2", "category_id": "cat_hotel", "amount": "200" })); // 默认 1 晚
    create(json!({ "title": "会议餐费", "category_id": "cat_food", "amount": "66" })); // 未分类

    let summary = repo.reimburse_summary(project_id).unwrap();
    let rows = summary["rows"].as_array().unwrap();
    let by_name: HashMap<&str, &Value> = rows
        .iter()
        .map(|row| (row["name"].as_str().unwrap(), row))
        .collect();

    assert_eq!(by_name["市内交通费"]["itemCount"], 1);
    assert_eq!(by_name["市内交通费"]["totalCents"], 3550);
    assert_eq!(by_name["车、船票"]["itemCount"], 1);
    assert_eq!(by_name["飞机票"]["itemCount"], 1);
    assert_eq!(by_name["住宿费"]["itemCount"], 2);
    assert_eq!(by_name["住宿费"]["nights"], 3); // 2 + 默认 1
    assert_eq!(by_name["餐饮补助"]["nights"], 3); // 项目 11-10 ~ 11-12 共 3 天
    assert_eq!(by_name["餐饮补助"]["totalCents"], 30000);
    assert_eq!(summary["unclassified"]["itemCount"], 1);
    assert_eq!(summary["unclassified"]["totalCents"], 6600);
    assert_eq!(summary["total"]["itemCount"], 6);
    assert_eq!(summary["total"]["itemsTotalCents"], 162150);
    assert_eq!(summary["total"]["mealCents"], 30000);
    assert_eq!(summary["total"]["totalCents"], 192150);
    assert_eq!(summary["total"]["totalAmountWords"], "壹仟玖佰贰拾壹元伍角整");
    assert_eq!(summary["total"]["projectTotalCents"], 192150);
    assert_eq!(summary["total"]["matchesProjectTotal"], Value::Bool(true));

    // 行号连续编号，餐饮补助作为项目级独立一行排在最后
    let labels: Vec<&str> = rows.iter().map(|row| row["label"].as_str().unwrap()).collect();
    assert_eq!(labels, vec!["1", "2", "3", "4", "5", "6", "7"]);
    assert_eq!(rows.last().unwrap()["kind"], "meal");

    assert_err_contains(repo.reimburse_summary("not-exists"), "项目不存在");
}

#[test]
fn reimburse_category_crud() {
    // 对应 tests/reimburse.test.mjs：报销分类管理：新增、重命名、切换统计方式、删除
    let t = common::TempDb::default("reimburse-crud");
    let repo = t.repo();
    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();

    let created = repo
        .create_reimburse_category(&json!({ "name": "会议费", "count_mode": "count" }))
        .unwrap();
    assert_eq!(created["name"], "会议费");
    let created_id = created["id"].as_str().unwrap();

    assert_err_contains(
        repo.create_reimburse_category(&json!({ "name": "飞机票" })),
        "已存在",
    );
    assert_err_contains(
        repo.create_reimburse_category(&json!({ "name": "x", "count_mode": "bad" })),
        "统计方式",
    );

    let renamed = repo
        .update_reimburse_category(created_id, &json!({ "name": "会务费", "count_mode": "days" }))
        .unwrap();
    assert_eq!(renamed["name"], "会务费");
    assert_eq!(renamed["countMode"], "days");

    let item = repo
        .create_item(
            project_id,
            &json!({
                "title": "会场租赁",
                "expense_date": "2026-11-10",
                "reimburse_category_id": created_id,
                "amount": "100",
            }),
        )
        .unwrap();
    let removed = repo.delete_reimburse_category(created_id).unwrap();
    assert_eq!(removed["affectedItems"], 1);
    // 删除后条目变回未分类
    assert_eq!(
        repo.get_item_detail(item["id"].as_str().unwrap())
            .unwrap()
            .unwrap()["reimburseCategoryId"],
        Value::Null
    );

    assert_err_contains(
        repo.update_reimburse_category(created_id, &json!({ "name": "x" })),
        "报销分类不存在",
    );
}

#[test]
fn auto_classify_project_items_fills_unclassified() {
    // 对应 tests/reimburse.test.mjs：一键归类：把未分类条目按类别+关键词补齐
    let t = common::TempDb::default("reimburse-auto-project");
    let repo = t.repo();
    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();

    // 模拟旧数据：直接写库，条目没有报销分类
    repo.create_item(
        project_id,
        &json!({ "title": "去无锡站", "category_id": "cat_taxi", "expense_date": "2026-11-28" }),
    )
    .unwrap();
    repo.create_item(
        project_id,
        &json!({ "title": "汉庭", "category_id": "cat_hotel", "expense_date": "2026-11-30" }),
    )
    .unwrap();
    repo.create_item(
        project_id,
        &json!({ "title": "无锡-杭州", "category_id": "cat_train_plane", "expense_date": "2026-11-30" }),
    )
    .unwrap();
    repo.create_item(
        project_id,
        &json!({ "title": "会议餐费", "category_id": "cat_food", "expense_date": "2026-11-30" }),
    )
    .unwrap();
    repo.conn()
        .execute(
            "UPDATE items SET reimburse_category_id = NULL WHERE project_id = ?",
            [project_id],
        )
        .unwrap();

    let result = repo.auto_classify_project_items(project_id).unwrap();
    assert_eq!(result["total"], 4);
    assert_eq!(result["updated"], 3); // 餐费无法识别

    let summary = repo.reimburse_summary(project_id).unwrap();
    assert_eq!(summary["unclassified"]["itemCount"], 1);
    let by_name: HashMap<&str, &Value> = summary["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row["name"].as_str().unwrap(), row))
        .collect();
    assert_eq!(by_name["市内交通费"]["itemCount"], 1);
    assert_eq!(by_name["住宿费"]["itemCount"], 1);
    assert_eq!(by_name["车、船票"]["itemCount"], 1);

    assert_err_contains(repo.auto_classify_project_items("not-exists"), "项目不存在");
}

#[test]
fn consistency_check_marks_mismatch_on_corrupted_data() {
    // 对应 tests/reimburse.test.mjs：一致性检查：汇总合计与项目总金额不符时标记（模拟数据损坏）
    let t = common::TempDb::default("reimburse-consistency");
    let repo = t.repo();
    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();

    let item = repo
        .create_item(
            project_id,
            &json!({
                "title": "打车去紫金港",
                "category_id": "cat_taxi",
                "expense_date": "2026-11-10",
                "amount": "35.5",
            }),
        )
        .unwrap();
    assert_eq!(
        repo.reimburse_summary(project_id).unwrap()["total"]["matchesProjectTotal"],
        Value::Bool(true)
    );

    // 模拟外部改库造成的数据损坏：关掉外键约束直接删掉被引用的分类，
    // 条目的 reimburse_category_id 变成“孤儿”，其金额既不在分类行也不在未分类行。
    repo.conn()
        .execute_batch("PRAGMA foreign_keys = OFF")
        .unwrap();
    repo.conn()
        .execute(
            "DELETE FROM reimburse_categories WHERE id = ?",
            [item["reimburseCategoryId"].as_str().unwrap()],
        )
        .unwrap();
    repo.conn()
        .execute_batch("PRAGMA foreign_keys = ON")
        .unwrap();

    let summary = repo.reimburse_summary(project_id).unwrap();
    assert_eq!(summary["total"]["projectTotalCents"], 33550); // 条目 35.50 + 3 天餐补 300
    assert_eq!(summary["total"]["totalCents"], 30000); // 只剩餐补行，条目金额丢失
    assert_eq!(summary["total"]["matchesProjectTotal"], Value::Bool(false));
}

#[test]
fn meal_allowance_rate_days_and_summary_linkage() {
    // 对应 tests/reimburse.test.mjs：餐饮补助：全局餐标、项目天数与汇总联动
    let t = common::TempDb::default("reimburse-meal");
    let repo = t.repo();
    let project = common::seed_project(repo); // 11-10 ~ 11-12 共 3 天
    let project_id = project["id"].as_str().unwrap();

    assert_eq!(project["tripDays"], 3);
    assert_eq!(project["mealDaysCustom"], Value::Null);
    assert_eq!(project["mealDays"], 3);
    assert_eq!(project["mealRateCents"], 10000);
    assert_eq!(project["mealCents"], 30000);
    assert_eq!(project["itemsTotalCents"], 0);
    assert_eq!(project["totalCents"], 30000);

    // 全局餐标修改后，所有项目立即按新标准计算
    assert_eq!(
        repo.update_meal_rate(&json!("120")).unwrap(),
        json!({ "mealRateCents": 12000 })
    );
    assert_eq!(
        repo.get_project(project_id).unwrap().unwrap()["mealCents"],
        36000
    );

    // 项目可单独覆盖天数；0 表示不计餐补
    assert_eq!(
        repo.update_project(project_id, &json!({ "meal_days": 2 }))
            .unwrap()["mealCents"],
        24000
    );
    let disabled = repo
        .update_project(project_id, &json!({ "meal_days": 0 }))
        .unwrap();
    assert_eq!(disabled["mealDaysCustom"], 0);
    assert_eq!(disabled["mealDays"], 0);
    assert_eq!(disabled["mealCents"], 0);
    assert_eq!(disabled["totalCents"], 0);
    let zero_summary = repo.reimburse_summary(project_id).unwrap();
    assert!(!zero_summary["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row.get("kind").and_then(Value::as_str) == Some("meal")));
    assert_eq!(zero_summary["total"]["totalCents"], 0);

    // 清空后回到“跟随出差天数”
    let restored = repo
        .update_project(project_id, &json!({ "meal_days": null }))
        .unwrap();
    assert_eq!(restored["mealDaysCustom"], Value::Null);
    assert_eq!(restored["mealDays"], 3);

    // 没有结束日期的项目按 1 天计
    let one_day = repo
        .create_project(&json!({ "name": "当天往返", "content": "x", "start_date": "2026-12-01" }))
        .unwrap();
    assert_eq!(one_day["tripDays"], 1);
    assert_eq!(one_day["mealCents"], 12000);

    // 校验
    assert_err_contains(repo.update_meal_rate(&json!("")), "不能为空");
    assert_err_contains(repo.update_meal_rate(&json!("abc")), "格式");
    assert_err_contains(
        repo.update_project(project_id, &json!({ "meal_days": -1 })),
        "餐标报销天数",
    );
    assert_err_contains(
        repo.update_project(project_id, &json!({ "meal_days": 3651 })),
        "餐标报销天数",
    );

    // 汇总中包含餐补行，且合计与项目总金额一致
    let summary = repo.reimburse_summary(project_id).unwrap();
    assert_eq!(summary["meal"]["rateCents"], 12000);
    assert_eq!(summary["meal"]["days"], 3);
    let last_row = summary["rows"].as_array().unwrap().last().unwrap();
    assert_eq!(last_row["name"], "餐饮补助");
    assert_eq!(last_row["totalCents"], 36000);
    assert_eq!(summary["total"]["totalCents"], 36000);
    assert_eq!(summary["total"]["matchesProjectTotal"], Value::Bool(true));
}
