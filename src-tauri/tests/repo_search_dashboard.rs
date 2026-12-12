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
    assert_eq!(data["summary"]["pendingAmountCents"], 10000);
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
