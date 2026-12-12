//! 搜索与概览统计的数据访问测试。移植自 Node 版 `tests/db.test.mjs` 的「搜索」「统计：概览」「类别：新增与删除」用例。

mod common;

use serde_json::{Value, json};

use invoice_manager::config::local_month_string;
use invoice_manager::repo::attachment::AttachmentInput;
use invoice_manager::repo::search::SearchFilters;

/// 与 Node 版 `tests/db.test.mjs` 的 `PNG_BYTES` 等价的最小附件字节。
const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";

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
fn search_chinese_wildcard_escape_filters_and_totals() {
    // 对应 tests/db.test.mjs：搜索：中文、通配符转义、筛选与合计
    let t = common::TempDb::default("search-basic");
    let repo = t.repo();
    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();

    let taxi = repo
        .create_item(
            project_id,
            &json!({
                "title": "打车去紫金港",
                "category_id": "cat_taxi",
                "expense_date": "2026-11-10",
                "amount": "88.00",
                "payee": "滴滴出行",
                "note": "100% 公务",
            }),
        )
        .unwrap();
    let food = repo
        .create_item(
            project_id,
            &json!({
                "title": "工作餐",
                "category_id": "cat_food",
                "expense_date": "2026-11-11",
                "amount": "66.50",
                "payee": "食堂",
                "reimburse_status": "submitted",
            }),
        )
        .unwrap();
    assert!(taxi["id"].as_str().is_some());
    assert!(food["id"].as_str().is_some());

    let by_name = repo
        .search(&SearchFilters {
            q: Some("打车".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_name["total"], 1);
    assert_eq!(by_name["rows"][0]["title"], "打车去紫金港");
    assert_eq!(by_name["totalAmountCents"], 8800);

    let by_percent = repo
        .search(&SearchFilters {
            q: Some("100%".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_percent["total"], 1);

    let by_project = repo
        .search(&SearchFilters {
            q: Some("浙大".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_project["total"], 2);

    let missing = repo
        .search(&SearchFilters {
            evidence: Some("missing".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(missing["total"], 2);
    assert!(
        missing["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| !row["missingNames"].as_array().unwrap().is_empty())
    );

    repo.add_attachment(&AttachmentInput {
        project_id: None,
        item_id: Some(taxi["id"].as_str().unwrap().to_string()),
        credential_type_id: Some("ct_invoice".to_string()),
        filename: "发票.pdf".to_string(),
        mime: "application/pdf".to_string(),
        data: PNG_BYTES.to_vec(),
    })
    .unwrap();

    let partial = repo
        .search(&SearchFilters {
            q: Some("打车".into()),
            evidence: Some("missing".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(partial["total"], 1);
    let mut names: Vec<&str> = partial["rows"][0]["missingNames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    names.sort();
    let mut expected = vec!["付款记录", "行程单"];
    expected.sort();
    assert_eq!(names, expected);

    let range = repo
        .search(&SearchFilters {
            from: Some("2026-11-11".into()),
            to: Some("2026-11-30".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(range["total"], 1);
    assert_eq!(range["rows"][0]["title"], "工作餐");

    let by_status = repo
        .search(&SearchFilters {
            reimburse_status: Some("submitted".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_status["total"], 1);

    assert_err_contains(
        repo.search(&SearchFilters {
            from: Some("2026-12-01".into()),
            to: Some("2026-11-01".into()),
            ..Default::default()
        }),
        "日期区间",
    );
}

#[test]
fn dashboard_summary_missing_pending_month_and_overdue() {
    // 对应 tests/db.test.mjs：统计：概览的待补、待报销、月度支出与逾期
    let t = common::TempDb::default("dashboard-basic");
    let repo = t.repo();
    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();

    repo.create_item(
        project_id,
        &json!({
            "title": "打车",
            "category_id": "cat_taxi",
            "expense_date": format!("{}-05", local_month_string(None)),
            "amount": "100",
            "deadline": "2026-11-20",
        }),
    )
    .unwrap();

    let data = repo.dashboard().unwrap();
    assert_eq!(data["summary"]["pendingCount"], 1);
    // 待报销金额 = 条目金额 + 该项目的餐饮补助（示例项目 3 天 × 100 元）。
    assert_eq!(data["summary"]["pendingMealCents"], 30000);
    assert_eq!(data["summary"]["pendingAmountCents"], 10000 + 30000);
    assert_eq!(data["summary"]["missingItems"], 1);
    assert_eq!(data["missingGroups"].as_array().unwrap().len(), 1);
    assert_eq!(
        data["missingGroups"][0]["items"][0]["missingNames"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn category_create_and_delete_preserves_item_and_search() {
    // 对应 tests/db.test.mjs：类别：新增与删除（条目转为未分类、默认凭据一并删除）
    let t = common::TempDb::default("category-search");
    let repo = t.repo();
    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();

    let category = repo.create_category(&json!({ "name": "加油费" })).unwrap();
    let category_id = category["id"].as_str().unwrap();
    assert_eq!(category["name"], "加油费");
    assert_eq!(category["builtin"], Value::Bool(false));
    assert_eq!(category["itemCount"], 0);
    assert_err_contains(repo.create_category(&json!({ "name": "加油费" })), "已存在");
    assert_err_contains(repo.create_category(&json!({ "name": "" })), "类别名称不能为空");

    repo.set_category_requirements(
        category_id,
        &[json!({ "credential_type_id": "ct_invoice", "required": true })],
    )
    .unwrap();
    let item = repo
        .create_item(
            project_id,
            &json!({
                "title": "自驾油费",
                "category_id": category_id,
                "expense_date": "2026-11-11",
                "amount": "200",
            }),
        )
        .unwrap();
    let item_id = item["id"].as_str().unwrap();
    assert_eq!(item["requirements"].as_array().unwrap().len(), 1);
    assert_eq!(item["categoryName"], "加油费");

    let result = repo.delete_category(category_id).unwrap();
    assert_eq!(result["affectedItems"], 1);
    assert_eq!(result["removedRequirements"], 1);
    assert!(
        !repo
            .get_bootstrap()
            .unwrap()["categories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"].as_str() == Some(category_id))
    );

    let refreshed = repo.get_item_detail(item_id).unwrap().unwrap();
    assert_eq!(refreshed["categoryId"], Value::Null);
    assert_eq!(refreshed["categoryName"], Value::Null);
    assert_eq!(
        refreshed["requirements"].as_array().unwrap().len(),
        1,
        "条目自身的凭据要求应保留"
    );
    assert_eq!(
        repo.search(&SearchFilters {
            q: Some("油费".into()),
            ..Default::default()
        })
        .unwrap()["total"],
        1
    );
    assert_err_contains(repo.delete_category(category_id), "不存在");
    assert_err_contains(repo.set_category_requirements(category_id, &[]), "类别不存在");
}

#[test]
fn search_filters_from_pairs_semantics() {
    // 覆盖 SearchFilters::from_pairs：重复键取第一个、空串按未提供、q 保留空串
    let filters = SearchFilters::from_pairs(vec![
        ("q".into(), "".into()),
        ("q".into(), "忽略后续".into()),
        ("project_id".into(), "".into()),
        ("project_id".into(), "p2".into()),
        ("category_id".into(), "cat_taxi".into()),
        ("category_id".into(), "cat_food".into()),
        ("evidence".into(), "missing".into()),
        ("limit".into(), "50".into()),
        ("offset".into(), "".into()),
    ]);
    assert_eq!(filters.q.as_deref(), Some(""));
    assert_eq!(filters.project_id, None);
    assert_eq!(filters.category_id.as_deref(), Some("cat_taxi"));
    assert_eq!(filters.evidence.as_deref(), Some("missing"));
    assert_eq!(filters.limit.as_deref(), Some("50"));
    assert_eq!(filters.offset, None);
    assert_eq!(filters.from, None);
    assert_eq!(filters.to, None);
    assert_eq!(filters.reimburse_status, None);
    assert_eq!(filters.sort, None);
}

#[test]
fn dashboard_pending_amount_includes_meal_allowance_following_the_project() {
    // 2.0.1 起：概览的“待报销金额”计入餐饮补助。餐补没有自己的报销状态，跟着项目走：
    // 项目里还有“待报销”条目时算，或者是没有任何条目的进行中项目。
    let t = common::TempDb::default("dashboard-meal-pending");
    let repo = t.repo();
    let summary = || repo.dashboard().unwrap()["summary"].clone();

    // 空库：什么都没有。
    assert_eq!(summary()["pendingAmountCents"], 0);

    // 进行中、没有任何条目的项目：项目列表里它的总金额就是餐补，概览同样算作待报销。
    repo.create_project(&json!({
        "name": "只有餐补的培训",
        "start_date": "2026-04-10",
        "end_date": "2026-04-11",
        "content": "两天培训",
    }))
    .unwrap();
    let data = summary();
    assert_eq!(data["pendingCount"], 0);
    assert_eq!(data["pendingMealCents"], 20000);
    assert_eq!(data["pendingAmountCents"], 20000);

    // 已完成且没有条目的项目不算。
    repo.create_project(&json!({
        "name": "已完成的空项目",
        "start_date": "2026-04-01",
        "content": "没有产生费用",
        "status": "done",
    }))
    .unwrap();
    assert_eq!(summary()["pendingMealCents"], 20000);

    let make_project = |payload: &Value| repo.create_project(payload).unwrap();
    let trip = make_project(&json!({ "name": "出差", "start_date": "2026-05-06", "end_date": "2026-05-08", "content": "三天" })); // 餐补 30000
    let no_meal = make_project(&json!({ "name": "不计餐补", "start_date": "2026-05-06", "end_date": "2026-05-06", "content": "餐标天数填 0", "meal_days": 0 }));
    let submitted = make_project(&json!({ "name": "已提交的项目", "start_date": "2026-05-20", "end_date": "2026-05-21", "content": "两天" })); // 餐补 20000
    let archived = make_project(&json!({ "name": "已归档但没报完", "start_date": "2026-05-28", "content": "一天", "status": "archived" })); // 餐补 10000

    let item = |project: &Value, title: &str, amount: &str, status: Option<&str>| {
        let mut payload = json!({ "title": title, "category_id": "cat_taxi", "expense_date": "2026-05-10", "amount": amount });
        if let Some(status) = status {
            payload["reimburse_status"] = json!(status);
        }
        repo.create_item(project["id"].as_str().unwrap(), &payload).unwrap()
    };
    item(&trip, "打车", "100", None);
    item(&trip, "已报销的门票", "50", Some("reimbursed"));
    item(&no_meal, "餐费", "30", None);
    item(&submitted, "已提交的条目", "80", Some("submitted"));
    item(&archived, "没报销的条目", "20", None);

    // 待报销条目：出差 100、不计餐补 30、已归档 20（已报销和已提交的不算）。
    // 待报销餐补：只有餐补的培训 200 + 出差 300 + 已归档 100 = 600；不计餐补与已提交的项目为 0。
    let data = summary();
    assert_eq!(data["pendingCount"], 3);
    assert_eq!(data["pendingMealCents"], 60000);
    assert_eq!(data["pendingAmountCents"], 15000 + 60000);

    // “出差”全部提交后它的餐补不再算待报销（已报销的条目不受影响，仍是已报销）。
    repo.bulk_update_item_status(trip["id"].as_str().unwrap(), "submitted").unwrap();
    let data = summary();
    assert_eq!(data["pendingCount"], 2);
    assert_eq!(data["pendingMealCents"], 30000);
    assert_eq!(data["pendingAmountCents"], 5000 + 30000);

    // 餐标变化会反映到餐补上：改为 150 元/天 → 2 天 300 + 1 天 150。
    repo.update_meal_rate(&json!(150)).unwrap();
    assert_eq!(summary()["pendingMealCents"], 45000);
}

#[test]
fn meal_cents_in_month_prorates_by_trip_days() {
    use invoice_manager::repo::dashboard::meal_cents_in_month;

    // 1 月 30 日到 2 月 2 日共 4 天，餐标 100 元/天：每月各 2 天。
    assert_eq!(meal_cents_in_month("2026-01-30", Some("2026-02-02"), None, 10000, "2026-02"), 20000);
    assert_eq!(meal_cents_in_month("2026-01-30", Some("2026-02-02"), None, 10000, "2026-01"), 20000);
    assert_eq!(meal_cents_in_month("2026-01-30", Some("2026-02-02"), None, 10000, "2026-03"), 0);
    // 不跨月：全额。
    assert_eq!(meal_cents_in_month("2026-02-10", Some("2026-02-12"), None, 10000, "2026-02"), 30000);
    // 没有结束日期：只算开始那一天。
    assert_eq!(meal_cents_in_month("2026-02-10", None, None, 10000, "2026-02"), 10000);
    assert_eq!(meal_cents_in_month("2026-02-10", None, None, 10000, "2026-01"), 0);
    // 自定义的餐标天数只改变总额，分摊比例仍按出差天数：
    // 3 天出差只报 1 天 = 100 元，落在当月 1 天 → 33.33 元；2 天 → 66.67 元（四舍五入到分）。
    assert_eq!(meal_cents_in_month("2026-01-30", Some("2026-02-01"), Some(1), 10000, "2026-02"), 3333);
    assert_eq!(meal_cents_in_month("2026-01-30", Some("2026-02-01"), Some(1), 10000, "2026-01"), 6667);
    assert_eq!(meal_cents_in_month("2026-01-29", Some("2026-01-31"), Some(1), 10000, "2026-01"), 10000);
    // 不计餐补、日期非法：0。
    assert_eq!(meal_cents_in_month("2026-01-30", Some("2026-02-02"), Some(0), 10000, "2026-02"), 0);
    assert_eq!(meal_cents_in_month("bad-date", Some("2026-02-02"), None, 10000, "2026-02"), 0);
}

#[test]
fn dashboard_month_spent_includes_prorated_meal_allowance() {
    use chrono::Datelike;
    use chrono::Duration;
    use invoice_manager::repo::dashboard::meal_cents_in_month;

    let t = common::TempDb::default("dashboard-month-meal");
    let repo = t.repo();
    let today = chrono::Local::now().date_naive();
    let iso = |day: chrono::NaiveDate| day.format("%Y-%m-%d").to_string();
    let this_month = local_month_string(None);

    // 出差从昨天到明天（含首尾共 3 天）：餐补里属于本月的部分按落在当月的天数分摊。
    let start = iso(today - Duration::days(1));
    let end = iso(today + Duration::days(1));
    let project = repo
        .create_project(&json!({ "name": "跨月出差", "start_date": start, "end_date": end, "content": "前后各一天" }))
        .unwrap();
    let project_id = project["id"].as_str().unwrap();
    let expected_meal = meal_cents_in_month(&start, Some(&end), None, 10000, &this_month);
    assert!(expected_meal > 0 && expected_meal <= 30000);

    let summary = || repo.dashboard().unwrap()["summary"].clone();
    assert_eq!(summary()["monthMealCents"], expected_meal);
    assert_eq!(summary()["monthSpentCents"], expected_meal);

    // 本月发生日期的条目金额照常计入；上个月的不计。
    let first_of_month = today.with_day(1).unwrap();
    repo.create_item(project_id, &json!({ "title": "本月打车", "category_id": "cat_taxi", "expense_date": iso(today), "amount": "66.60" })).unwrap();
    repo.create_item(project_id, &json!({ "title": "上月的条目", "category_id": "cat_taxi", "expense_date": iso(first_of_month - Duration::days(1)), "amount": "10" })).unwrap();
    assert_eq!(summary()["monthSpentCents"], 6660 + expected_meal);
}
