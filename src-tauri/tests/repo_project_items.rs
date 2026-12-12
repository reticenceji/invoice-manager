//! 项目 / 条目 / 凭据要求 / 附件数据访问测试。
//! 逐条移植自 Node 版 `tests/db.test.mjs` 与 `tests/reimburse.test.mjs`。

mod common;

use serde_json::{Value, json};

use invoice_manager::repo::attachment::AttachmentInput;

/// 1x1 透明 PNG（与 Node 版 `tests/helpers.mjs` 中的 PNG_BYTES 相同）。
const PNG_BYTES: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn assert_err_contains<T: std::fmt::Debug>(result: invoice_manager::error::AppResult<T>, needle: &str) {
    let err = result.expect_err(&format!("预期报错包含「{needle}」"));
    assert!(
        err.message.contains(needle),
        "实际错误信息「{}」未包含「{}」",
        err.message,
        needle
    );
}

#[test]
fn project_create_validate_update_and_list_stats() {
    // 对应 tests/db.test.mjs：项目：创建、校验、更新与列表统计
    let t = common::TempDb::default("project-crud");
    let repo = t.repo();

    assert_err_contains(
        repo.create_project(&json!({ "name": "", "content": "x", "start_date": "2026-01-01" })),
        "项目名称",
    );
    assert_err_contains(
        repo.create_project(&json!({ "name": "x", "content": "", "start_date": "2026-01-01" })),
        "项目内容",
    );
    assert_err_contains(
        repo.create_project(&json!({
            "name": "x",
            "content": "y",
            "start_date": "2026-02-01",
            "end_date": "2026-01-01",
        })),
        "结束日期",
    );
    // 与原用例一致：外形正确但不是真实日期 → “不是有效日期”。
    assert_err_contains(
        repo.create_project(&json!({ "name": "x", "content": "y", "start_date": "2026-02-30" })),
        "有效日期",
    );

    let project = common::seed_project(repo);
    assert_eq!(project["name"], "杭州浙大出差");
    assert_eq!(project["itemCount"], 0);
    let project_id = project["id"].as_str().unwrap();

    repo.create_item(
        project_id,
        &json!({
            "title": "打车去紫金港",
            "category_id": "cat_taxi",
            "expense_date": "2026-11-10",
            "amount": "1,234.5",
            "payee": "滴滴出行",
        }),
    )
    .unwrap();

    let list = repo.list_projects(None, Some("浙大")).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["itemCount"], 1);
    // 11-10 ~ 11-12 共 3 天，默认餐标 100 元/天，项目总金额包含餐补。
    assert_eq!(list[0]["itemsTotalCents"], 123450);
    assert_eq!(list[0]["mealDays"], 3);
    assert_eq!(list[0]["mealRateCents"], 10000);
    assert_eq!(list[0]["mealCents"], 30000);
    assert_eq!(list[0]["totalCents"], 153450);

    let updated = repo
        .update_project(project_id, &json!({ "status": "done", "end_date": "2026-11-13" }))
        .unwrap();
    assert_eq!(updated["status"], "done");
    assert_eq!(updated["endDate"], "2026-11-13");
    assert_eq!(repo.list_projects(Some("active"), None).unwrap().len(), 0);
    assert_eq!(repo.list_projects(Some("done"), None).unwrap().len(), 1);
}

#[test]
fn item_template_requirements_and_auto_ready_with_attachments() {
    // 对应 tests/db.test.mjs：条目：按类别模板生成凭据要求，附件满足后自动齐备
    let t = common::TempDb::default("item-template");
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
                "amount": "123.50",
                "payee": "滴滴出行",
            }),
        )
        .unwrap();
    let item_id = item["id"].as_str().unwrap();
    let reqs = item["requirements"].as_array().unwrap();
    assert_eq!(reqs.len(), 3);
    assert_eq!(item["amountCents"], 12350);
    assert_eq!(item["reqDone"], 0);
    assert_eq!(item["ready"], Value::Bool(false));

    for req in reqs {
        repo.add_attachment(&AttachmentInput {
            project_id: None,
            item_id: Some(item_id.to_string()),
            credential_type_id: Some(req["credentialTypeId"].as_str().unwrap().to_string()),
            filename: format!("{}.pdf", req["credentialName"].as_str().unwrap()),
            mime: "application/pdf".to_string(),
            data: PNG_BYTES.to_vec(),
        })
        .unwrap();
    }

    let refreshed = repo.get_item_detail(item_id).unwrap().unwrap();
    assert_eq!(refreshed["reqDone"], 3);
    assert_eq!(refreshed["ready"], Value::Bool(true));
    assert_eq!(refreshed["attachmentCount"], 3);

    let project_after = repo.get_project(project_id).unwrap().unwrap();
    assert_eq!(project_after["missingRequired"], 0);
    assert_eq!(project_after["requiredDone"], 3);
    assert_eq!(project_after["readyItems"], 1);
}

#[test]
fn item_validation_manual_satisfy_and_requirement_crud() {
    // 对应 tests/db.test.mjs：条目：金额/日期/类别校验，手工标记齐备与要求增删
    let t = common::TempDb::default("item-validation");
    let repo = t.repo();

    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();

    assert_err_contains(
        repo.create_item(
            project_id,
            &json!({
                "title": "x",
                "category_id": "cat_taxi",
                "expense_date": "2026-11-10",
                "amount": "1.234",
            }),
        ),
        "金额格式",
    );
    assert_err_contains(
        repo.create_item(
            project_id,
            &json!({
                "title": "x",
                "category_id": "cat_taxi",
                "expense_date": "2026-11-31",
            }),
        ),
        "有效日期",
    );
    assert_err_contains(
        repo.create_item(
            project_id,
            &json!({
                "title": "x",
                "category_id": "cat_unknown",
                "expense_date": "2026-11-10",
            }),
        ),
        "类别不存在",
    );

    let item = repo
        .create_item(
            project_id,
            &json!({
                "title": "会议室租用",
                "category_id": "cat_meeting",
                "expense_date": "2026-11-11",
            }),
        )
        .unwrap();
    let item_id = item["id"].as_str().unwrap();
    let req_names: Vec<&str> = item["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["credentialName"].as_str().unwrap())
        .collect();
    assert_eq!(req_names, vec!["发票", "审批单"]);

    let first_id = item["requirements"][0]["id"].as_str().unwrap();
    let manual = repo
        .update_requirement(first_id, &json!({ "satisfied_manual": true }))
        .unwrap();
    assert_eq!(manual["item"]["reqDone"], 1);
    let first_after = manual["item"]["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"].as_str() == Some(first_id))
        .unwrap();
    assert_eq!(first_after["satisfied"], Value::Bool(true));

    let added = repo
        .add_requirement(item_id, &json!({ "name": "电子签收单", "required": false }))
        .unwrap();
    assert_eq!(added["item"]["requirements"].as_array().unwrap().len(), 3);
    assert_eq!(added["item"]["requirements"][2]["credentialName"], "电子签收单");
    assert_eq!(added["item"]["requirements"][2]["required"], Value::Bool(false));
    assert_err_contains(
        repo.add_requirement(item_id, &json!({ "name": "电子签收单" })),
        "已存在",
    );

    let first_req_id = added["item"]["requirements"][0]["id"].as_str().unwrap();
    let removed = repo.delete_requirement(first_req_id).unwrap();
    assert_eq!(removed["item"]["requirements"].as_array().unwrap().len(), 2);
    assert_eq!(removed["item"]["ready"], Value::Bool(false));
}

#[test]
fn attachment_kept_as_other_after_requirement_deleted_and_cascades_on_item_delete() {
    // 对应 tests/db.test.mjs：附件：删除要求后附件保留为“其他附件”，删除条目级联清理
    let t = common::TempDb::default("attachment-cascade");
    let repo = t.repo();

    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();
    let item = repo
        .create_item(
            project_id,
            &json!({
                "title": "打车",
                "category_id": "cat_taxi",
                "expense_date": "2026-11-10",
            }),
        )
        .unwrap();
    let item_id = item["id"].as_str().unwrap();
    let req = &item["requirements"][0];
    let attachment = repo
        .add_attachment(&AttachmentInput {
            project_id: None,
            item_id: Some(item_id.to_string()),
            credential_type_id: Some(req["credentialTypeId"].as_str().unwrap().to_string()),
            filename: "行程单.png".to_string(),
            mime: "image/png".to_string(),
            data: PNG_BYTES.to_vec(),
        })
        .unwrap();
    let att_id = attachment["id"].as_str().unwrap();

    repo.delete_requirement(req["id"].as_str().unwrap()).unwrap();
    let after = repo.get_item_detail(item_id).unwrap().unwrap();
    assert_eq!(after["requirements"].as_array().unwrap().len(), 2);
    assert_eq!(after["otherAttachments"].as_array().unwrap().len(), 1);
    assert_eq!(after["otherAttachments"][0]["id"], att_id);

    repo.delete_item(item_id).unwrap();
    assert!(repo.get_item_detail(item_id).unwrap().is_none());
    assert!(repo.get_attachment(att_id).unwrap().is_none());
}

#[test]
fn bulk_update_item_status_transitions() {
    // 对应 tests/db.test.mjs：项目批量状态：全部提交只推进待报销，全部报销推进未报销
    let t = common::TempDb::default("bulk-status");
    let repo = t.repo();

    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();
    let pending = repo
        .create_item(
            project_id,
            &json!({
                "title": "待报销",
                "category_id": "cat_food",
                "expense_date": "2026-11-10",
            }),
        )
        .unwrap();
    let submitted = repo
        .create_item(
            project_id,
            &json!({
                "title": "已提交",
                "category_id": "cat_food",
                "expense_date": "2026-11-10",
                "reimburse_status": "submitted",
            }),
        )
        .unwrap();
    let reimbursed = repo
        .create_item(
            project_id,
            &json!({
                "title": "已报销",
                "category_id": "cat_food",
                "expense_date": "2026-11-10",
                "reimburse_status": "reimbursed",
            }),
        )
        .unwrap();

    let pending_id = pending["id"].as_str().unwrap();
    let submitted_id = submitted["id"].as_str().unwrap();
    let reimbursed_id = reimbursed["id"].as_str().unwrap();

    let first = repo.bulk_update_item_status(project_id, "submitted").unwrap();
    assert_eq!(first["updated"], 1);
    assert_eq!(repo.get_item_detail(pending_id).unwrap().unwrap()["reimburseStatus"], "submitted");
    assert_eq!(repo.get_item_detail(submitted_id).unwrap().unwrap()["reimburseStatus"], "submitted");
    assert_eq!(repo.get_item_detail(reimbursed_id).unwrap().unwrap()["reimburseStatus"], "reimbursed");

    let second = repo.bulk_update_item_status(project_id, "submitted").unwrap();
    assert_eq!(second["updated"], 0);

    let third = repo.bulk_update_item_status(project_id, "reimbursed").unwrap();
    assert_eq!(third["updated"], 2);
    for id in [pending_id, submitted_id, reimbursed_id] {
        assert_eq!(repo.get_item_detail(id).unwrap().unwrap()["reimburseStatus"], "reimbursed");
    }

    assert_err_contains(repo.bulk_update_item_status(project_id, "pending"), "报销状态");
    assert_err_contains(repo.bulk_update_item_status("missing-project", "submitted"), "项目不存在");
}

#[test]
fn item_reimburse_category_and_nights_explicit_and_validation() {
    // 对应 tests/reimburse.test.mjs：条目报销分类与天数的显式设置与校验
    let t = common::TempDb::default("reimburse-item");
    let repo = t.repo();

    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();
    let hotel = repo
        .create_item(
            project_id,
            &json!({
                "title": "汉庭两晚",
                "category_id": "cat_hotel",
                "expense_date": "2026-11-10",
                "reimburse_category_id": "rc_hotel",
                "nights": 2,
            }),
        )
        .unwrap();
    assert_eq!(hotel["reimburseCategoryName"], "住宿费");
    assert_eq!(hotel["nights"], 2);

    assert_err_contains(
        repo.create_item(
            project_id,
            &json!({
                "title": "x",
                "expense_date": "2026-11-10",
                "reimburse_category_id": "rc_hotel",
                "nights": 0,
            }),
        ),
        "天数",
    );
    assert_err_contains(
        repo.create_item(
            project_id,
            &json!({
                "title": "x",
                "expense_date": "2026-11-10",
                "reimburse_category_id": "not-exists",
            }),
        ),
        "报销分类不存在",
    );

    let hotel_id = hotel["id"].as_str().unwrap();
    let cleared = repo
        .update_item(hotel_id, &json!({ "reimburse_category_id": null, "nights": null }))
        .unwrap();
    assert_eq!(cleared["reimburseCategoryId"], Value::Null);
    assert_eq!(cleared["nights"], Value::Null);
}

#[test]
fn project_delete_and_list_project_materials_order() {
    // 补充覆盖 deleteProject、getAttachment、deleteAttachment 与 listProjectMaterials 排序。
    let t = common::TempDb::default("materials-order");
    let repo = t.repo();

    let project = common::seed_project(repo);
    let project_id = project["id"].as_str().unwrap();
    let item = repo
        .create_item(
            project_id,
            &json!({
                "title": "打车",
                "category_id": "cat_taxi",
                "expense_date": "2026-11-10",
            }),
        )
        .unwrap();
    let item_id = item["id"].as_str().unwrap();

    // 1. 条目“其他附件”
    repo.add_attachment(&AttachmentInput {
        project_id: None,
        item_id: Some(item_id.to_string()),
        credential_type_id: None,
        filename: "other.png".to_string(),
        mime: "image/png; charset=utf-8".to_string(),
        data: PNG_BYTES.to_vec(),
    })
    .unwrap();
    // 2. 条目凭据附件
    let att_req = repo
        .add_attachment(&AttachmentInput {
            project_id: None,
            item_id: Some(item_id.to_string()),
            credential_type_id: Some("ct_invoice".to_string()),
            filename: "invoice.png".to_string(),
            mime: "image/png".to_string(),
            data: PNG_BYTES.to_vec(),
        })
        .unwrap();
    // 3. 项目级附件（应排最前）
    repo.add_attachment(&AttachmentInput {
        project_id: Some(project_id.to_string()),
        item_id: None,
        credential_type_id: Some("ct_invoice".to_string()), // 项目级附件应忽略 credential_type_id
        filename: "project.png".to_string(),
        mime: "image/png".to_string(),
        data: PNG_BYTES.to_vec(),
    })
    .unwrap();

    let loaded = repo.get_attachment(att_req["id"].as_str().unwrap()).unwrap().unwrap();
    assert_eq!(loaded.filename(), "invoice.png");
    assert_eq!(loaded.mime(), "image/png");
    assert_eq!(loaded.data, PNG_BYTES);
    assert!(!loaded.row.contains_key("data"));

    let (proj_meta, materials) = repo.list_project_materials(project_id).unwrap();
    assert_eq!(proj_meta["id"], project_id);
    let names: Vec<&str> = materials.iter().map(|m| m.filename.as_str()).collect();
    assert_eq!(names, vec!["project.png", "invoice.png", "other.png"]);

    let deleted_att = repo.delete_attachment(att_req["id"].as_str().unwrap()).unwrap();
    assert_eq!(deleted_att["deleted"], Value::Bool(true));
    assert_eq!(deleted_att["itemId"], item_id);

    let deleted_proj = repo.delete_project(project_id).unwrap();
    assert_eq!(deleted_proj["deleted"], Value::Bool(true));
    assert_eq!(deleted_proj["attachmentCount"], 2);
    assert!(repo.get_project(project_id).unwrap().is_none());
}
