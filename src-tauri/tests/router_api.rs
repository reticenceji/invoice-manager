//! 路由层测试。移植自 Node 版 `tests/api.test.mjs` 与 `tests/reimburse.test.mjs` 的 HTTP 用例。

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use invoice_manager::config::Config;
use invoice_manager::error::AppResult;
use invoice_manager::host::{FileFilter, HostServices};
use invoice_manager::router::ApiContext;
use serde_json::{Value, json};

const PDF_BYTES: &[u8] = b"%PDF-1.4\n%test\n%%EOF\n";

struct MockHost {
    root: PathBuf,
}

impl HostServices for MockHost {
    fn pick_directory(&self, _initial_dir: Option<&Path>, _title: &str) -> AppResult<Option<PathBuf>> {
        let picked = self.root.join("picked-dir");
        let _ = fs::create_dir_all(&picked);
        Ok(Some(picked))
    }

    fn open_path(&self, _path: &Path) -> AppResult<()> {
        Ok(())
    }

    fn save_file(&self, default_name: &str, _filters: &[FileFilter]) -> AppResult<Option<PathBuf>> {
        let dir = self.root.join("saved");
        let _ = fs::create_dir_all(&dir);
        let safe: String = default_name
            .chars()
            .map(|c| if r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
            .collect();
        Ok(Some(dir.join(if safe.is_empty() { "export" } else { &safe })))
    }
}

struct TestEnv {
    db: common::TempDb,
    config: Config,
    host: MockHost,
    started_at: Instant,
}

impl TestEnv {
    fn new(tag: &str, max_upload_mb: f64) -> Self {
        let max_upload_bytes = (max_upload_mb * 1024.0 * 1024.0).round() as i64;
        let db = common::TempDb::new(tag, max_upload_bytes);
        let config = Config {
            home_dir: db.dir.clone(),
            config_file: db.dir.join("config.json"),
            data_dir: db.dir.clone(),
            db_path: db.db_path.clone(),
            backup_dir: db.dir.join("backups"),
            auto_backup: false,
            max_upload_mb,
            env_data_dir: None,
            data_dir_configured: true,
            configured_data_dir: None,
        };
        let host = MockHost { root: db.dir.clone() };
        Self {
            db,
            config,
            host,
            started_at: Instant::now(),
        }
    }

    fn default(tag: &str) -> Self {
        Self::new(tag, 50.0)
    }

    fn ctx(&self) -> ApiContext<'_> {
        ApiContext {
            repo: self.db.repo(),
            config: &self.config,
            version: "test",
            host: &self.host,
            started_at: self.started_at,
        }
    }
}

/// 对应 `tests/api.test.mjs`：「HTTP：项目 → 条目 → 凭据附件 → 搜索/导出 的完整流程」。
#[test]
fn full_project_item_attachment_search_export_flow() {
    let env = TestEnv::default("flow");
    let ctx = env.ctx();

    let boot = ctx.handle("GET", "/api/bootstrap", None).unwrap();
    assert_eq!(boot.status, 200);
    assert_eq!(boot.body["ok"], true);
    assert!(boot.body["categories"].as_array().unwrap().len() >= 8);
    assert!(boot.body["dataFile"].as_str().unwrap().ends_with("invoice-manager.db"));

    let created = ctx
        .handle(
            "POST",
            "/api/projects",
            Some(json!({
                "name": "杭州浙大出差",
                "start_date": "2026-11-10",
                "end_date": "2026-11-12",
                "content": "参加浙江大学实验室合作会议，往返杭州。",
            })),
        )
        .unwrap();
    assert_eq!(created.status, 201);
    let project_id = created.body["project"]["id"].as_str().unwrap().to_string();

    let item_res = ctx
        .handle(
            "POST",
            &format!("/api/projects/{project_id}/items"),
            Some(json!({
                "title": "打车去紫金港",
                "category_id": "cat_taxi",
                "expense_date": "2026-11-10",
                "amount": "88.5",
                "payee": "滴滴出行",
                "note": "会议报到",
            })),
        )
        .unwrap();
    assert_eq!(item_res.status, 201);
    let item = &item_res.body["item"];
    let item_id = item["id"].as_str().unwrap().to_string();
    let reqs = item["requirements"].as_array().unwrap();
    assert_eq!(reqs.len(), 3);
    assert_eq!(item["ready"], false);

    let mut uploaded_ids = Vec::new();
    for req in reqs {
        let ct_id = req["credentialTypeId"].as_str().unwrap();
        let ct_name = req["credentialName"].as_str().unwrap();
        let res = ctx
            .upload_attachment(
                &format!("/api/items/{item_id}/attachments?credential_type_id={ct_id}"),
                &format!("{ct_name}.pdf"),
                "application/pdf",
                PDF_BYTES.to_vec(),
            )
            .unwrap();
        assert_eq!(res.status, 201);
        uploaded_ids.push(res.body["attachment"]["id"].as_str().unwrap().to_string());
    }

    let detail = ctx.handle("GET", &format!("/api/projects/{project_id}"), None).unwrap();
    assert_eq!(detail.body["project"]["items"][0]["reqDone"], 3);
    assert_eq!(detail.body["project"]["items"][0]["ready"], true);
    assert_eq!(detail.body["project"]["requiredTotal"], 3);

    // 保存附件并校验内容与原字节一致
    let att_id = &uploaded_ids[0];
    let saved_att = ctx.save_attachment(att_id, "").unwrap();
    let saved_att_path = PathBuf::from(saved_att["path"].as_str().unwrap());
    assert_eq!(fs::read(&saved_att_path).unwrap(), PDF_BYTES);

    let search = ctx.handle("GET", "/api/search?q=%E6%89%93%E8%BD%A6", None).unwrap();
    assert_eq!(search.body["total"], 1);
    assert_eq!(search.body["rows"][0]["projectName"], "杭州浙大出差");
    assert_eq!(search.body["rows"][0]["amountCents"], 8850);

    let csv_res = ctx.export_csv("q=%E6%89%93%E8%BD%A6").unwrap();
    let csv_path = PathBuf::from(csv_res["path"].as_str().unwrap());
    let csv_name = csv_path.file_name().unwrap().to_string_lossy();
    assert!(csv_name.starts_with("发票报销清单-") && csv_name.ends_with(".csv"));
    let csv_bytes = fs::read(&csv_path).unwrap();
    assert_eq!(&csv_bytes[..3], &[0xEF, 0xBB, 0xBF]);
    let csv_text = String::from_utf8(csv_bytes).unwrap();
    assert!(csv_text.contains("杭州浙大出差"));
    assert!(csv_text.contains("打车去紫金港"));
    assert!(csv_text.contains("88.50"));

    let dashboard = ctx.handle("GET", "/api/dashboard", None).unwrap();
    assert_eq!(dashboard.body["summary"]["pendingCount"], 1);
    // 待报销金额 = 条目金额 + 项目的餐饮补助（示例项目 3 天 × 100 元）。
    assert_eq!(dashboard.body["summary"]["pendingMealCents"], 30000);
    assert_eq!(dashboard.body["summary"]["pendingAmountCents"], 8850 + 30000);
    assert_eq!(dashboard.body["missingGroups"].as_array().unwrap().len(), 0);

    let patched = ctx
        .handle(
            "PATCH",
            &format!("/api/items/{item_id}"),
            Some(json!({ "reimburse_status": "submitted" })),
        )
        .unwrap();
    assert_eq!(patched.body["item"]["reimburseStatus"], "submitted");

    let deletion = ctx.handle("DELETE", &format!("/api/attachments/{att_id}"), None).unwrap();
    assert_eq!(deletion.status, 200);
    let after_delete = ctx.handle("GET", &format!("/api/projects/{project_id}"), None).unwrap();
    assert_eq!(after_delete.body["project"]["items"][0]["reqDone"], 2);
    assert_eq!(after_delete.body["project"]["items"][0]["ready"], false);

    let backup = ctx.handle("POST", "/api/backup", None).unwrap();
    assert_eq!(backup.body["ok"], true);
    assert!(Path::new(backup.body["backup"]["file"].as_str().unwrap()).exists());
    assert!(env.db.dir.join("backups").exists());
    assert_eq!(backup.body["backups"].as_array().unwrap().len(), 1);
}

/// 对应 `tests/api.test.mjs`：「HTTP：校验错误、404/405 与安全防护」（校验错误与 404/405 部分）。
#[test]
fn validation_errors_and_404_405() {
    let env = TestEnv::default("errors");
    let ctx = env.ctx();

    let bad_project = ctx
        .handle(
            "POST",
            "/api/projects",
            Some(json!({
                "name": "缺少内容",
                "start_date": "2026-01-01",
            })),
        )
        .unwrap_err();
    assert_eq!(bad_project.status, 400);
    assert!(bad_project.message.contains("项目内容"));

    let missing = ctx.handle("GET", "/api/projects/not-exists", None).unwrap_err();
    assert_eq!(missing.status, 404);
    assert_eq!(missing.code, "not_found");

    let method_not_allowed = ctx.handle("PUT", "/api/projects", None).unwrap_err();
    assert_eq!(method_not_allowed.status, 405);
    assert_eq!(method_not_allowed.code, "method_not_allowed");

    let bad_json = ctx.handle("POST", "/api/projects", Some(json!([1, 2, 3]))).unwrap_err();
    assert_eq!(bad_json.status, 400);
    assert_eq!(bad_json.code, "invalid_json");

    let unknown_api = ctx.handle("GET", "/api/nope", None).unwrap_err();
    assert_eq!(unknown_api.status, 404);
    assert_eq!(unknown_api.code, "not_found");
}

/// 对应 `tests/api.test.mjs`：「HTTP：非法凭据操作与附件大小限制」。
#[test]
fn invalid_credentials_and_attachment_size_limit() {
    let env = TestEnv::new("limits", 0.001);
    let ctx = env.ctx();

    let created = ctx
        .handle(
            "POST",
            "/api/projects",
            Some(json!({
                "name": "限额测试",
                "start_date": "2026-11-01",
                "content": "测试附件上限",
            })),
        )
        .unwrap();
    let project_id = created.body["project"]["id"].as_str().unwrap().to_string();

    let item_res = ctx
        .handle(
            "POST",
            &format!("/api/projects/{project_id}/items"),
            Some(json!({
                "title": "大文件",
                "category_id": "cat_taxi",
                "expense_date": "2026-11-01",
            })),
        )
        .unwrap();
    let item_id = item_res.body["item"]["id"].as_str().unwrap().to_string();

    let too_large = ctx
        .upload_attachment(
            &format!("/api/items/{item_id}/attachments"),
            "big.pdf",
            "application/pdf",
            vec![1u8; 4096],
        )
        .unwrap_err();
    assert_eq!(too_large.status, 413);
    assert_eq!(too_large.code, "payload_too_large");
    assert!(too_large.message.contains("超过限制"));

    let empty = ctx
        .upload_attachment(
            &format!("/api/items/{item_id}/attachments"),
            "空.pdf",
            "application/pdf",
            Vec::new(),
        )
        .unwrap_err();
    assert_eq!(empty.status, 400);
    assert_eq!(empty.code, "empty_attachment");

    let dup_req = ctx
        .handle(
            "POST",
            &format!("/api/items/{item_id}/requirements"),
            Some(json!({ "credential_type_id": "ct_invoice" })),
        )
        .unwrap_err();
    assert_eq!(dup_req.status, 409);

    let used_type = ctx.handle("DELETE", "/api/credential-types/ct_invoice", None).unwrap_err();
    assert_eq!(used_type.status, 409);
    assert!(used_type.message.contains("无法删除"));

    let bad_amount = ctx
        .handle(
            "POST",
            &format!("/api/projects/{project_id}/items"),
            Some(json!({
                "title": "金额错误",
                "expense_date": "2026-11-02",
                "amount": "12.345",
            })),
        )
        .unwrap_err();
    assert_eq!(bad_amount.status, 400);
    assert!(bad_amount.message.contains("金额"));
}

/// 对应 `tests/api.test.mjs`：「HTTP：类别的创建与删除」。
#[test]
fn category_create_and_delete() {
    let env = TestEnv::default("category");
    let ctx = env.ctx();

    let created = ctx
        .handle("POST", "/api/categories", Some(json!({ "name": "加油费" })))
        .unwrap();
    assert_eq!(created.status, 201);
    assert_eq!(created.body["category"]["name"], "加油费");
    let id = created.body["category"]["id"].as_str().unwrap().to_string();

    let boot = ctx.handle("GET", "/api/bootstrap", None).unwrap();
    let category = boot.body["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == id)
        .expect("bootstrap 应包含新建类别");
    assert_eq!(category["itemCount"], 0);

    let duplicate = ctx
        .handle("POST", "/api/categories", Some(json!({ "name": "加油费" })))
        .unwrap_err();
    assert_eq!(duplicate.status, 409);

    let put = ctx
        .handle(
            "PUT",
            &format!("/api/categories/{id}/requirements"),
            Some(json!({
                "requirements": [{ "credential_type_id": "ct_invoice", "required": true }],
            })),
        )
        .unwrap();
    assert_eq!(put.status, 200);

    let deleted = ctx.handle("DELETE", &format!("/api/categories/{id}"), None).unwrap();
    assert_eq!(deleted.status, 200);
    assert_eq!(deleted.body["affectedItems"], 0);
    assert_eq!(deleted.body["removedRequirements"], 1);

    let boot_after = ctx.handle("GET", "/api/bootstrap", None).unwrap();
    assert!(
        !boot_after.body["categories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"] == id)
    );
}

/// 对应 `tests/api.test.mjs`：「HTTP：项目批量提交 / 批量报销」。
#[test]
fn project_bulk_submit_and_reimburse() {
    let env = TestEnv::default("bulk");
    let ctx = env.ctx();

    let created = ctx
        .handle(
            "POST",
            "/api/projects",
            Some(json!({
                "name": "批量状态项目",
                "start_date": "2026-11-01",
                "content": "批量更新报销状态",
            })),
        )
        .unwrap();
    let project_id = created.body["project"]["id"].as_str().unwrap().to_string();

    for (title, status) in [
        ("条目一", "pending"),
        ("条目二", "submitted"),
        ("条目三", "reimbursed"),
    ] {
        let res = ctx
            .handle(
                "POST",
                &format!("/api/projects/{project_id}/items"),
                Some(json!({
                    "title": title,
                    "category_id": "cat_food",
                    "expense_date": "2026-11-02",
                    "reimburse_status": status,
                })),
            )
            .unwrap();
        assert_eq!(res.status, 201);
    }

    let submit_all = ctx
        .handle(
            "POST",
            &format!("/api/projects/{project_id}/bulk-status"),
            Some(json!({ "status": "submitted" })),
        )
        .unwrap();
    assert_eq!(submit_all.status, 200);
    assert_eq!(submit_all.body["updated"], 1);

    let project = ctx.handle("GET", &format!("/api/projects/{project_id}"), None).unwrap();
    let statuses: Vec<&str> = project.body["project"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["reimburseStatus"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, vec!["submitted", "submitted", "reimbursed"]);

    let reimburse_all = ctx
        .handle(
            "POST",
            &format!("/api/projects/{project_id}/bulk-status"),
            Some(json!({ "status": "reimbursed" })),
        )
        .unwrap();
    assert_eq!(reimburse_all.body["updated"], 2);

    let project = ctx.handle("GET", &format!("/api/projects/{project_id}"), None).unwrap();
    assert!(
        project.body["project"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["reimburseStatus"] == "reimbursed")
    );

    let invalid = ctx
        .handle(
            "POST",
            &format!("/api/projects/{project_id}/bulk-status"),
            Some(json!({ "status": "pending" })),
        )
        .unwrap_err();
    assert_eq!(invalid.status, 400);

    let missing = ctx
        .handle(
            "POST",
            "/api/projects/missing/bulk-status",
            Some(json!({ "status": "submitted" })),
        )
        .unwrap_err();
    assert_eq!(missing.status, 404);
}

/// 对应 `tests/api.test.mjs`：「HTTP：前端修改数据目录（校验、写 config.json、复制当前数据）」。
#[test]
fn change_data_dir_setting_and_copy_current() {
    let env = TestEnv::default("datadir");
    let ctx = env.ctx();

    let boot0 = ctx.handle("GET", "/api/bootstrap", None).unwrap();
    assert!(boot0.body["configFile"].as_str().unwrap().ends_with("config.json"));
    assert_eq!(boot0.body["activeDataDir"], env.db.dir.to_string_lossy().as_ref());
    assert_eq!(boot0.body["configuredDataDir"], Value::Null);

    let empty = ctx
        .handle("PUT", "/api/settings/data-dir", Some(json!({ "dataDir": "" })))
        .unwrap_err();
    assert_eq!(empty.status, 400);
    assert!(empty.message.contains("不能为空"));

    let file_target = env.db.dir.join("not-a-dir");
    fs::write(&file_target, "x").unwrap();
    let invalid = ctx
        .handle(
            "PUT",
            "/api/settings/data-dir",
            Some(json!({ "dataDir": file_target.to_string_lossy() })),
        )
        .unwrap_err();
    assert_eq!(invalid.status, 400);
    assert!(invalid.message.contains("不是目录"));

    let saved = ctx
        .handle(
            "PUT",
            "/api/settings/data-dir",
            Some(json!({
                "dataDir": "moved-data",
                "copyCurrent": true,
            })),
        )
        .unwrap();
    assert_eq!(saved.status, 200);
    assert_eq!(saved.body["savedDataDir"], "moved-data");
    let moved_dir = env.db.dir.join("moved-data");
    assert_eq!(saved.body["resolvedDataDir"], moved_dir.to_string_lossy().as_ref());
    assert_eq!(saved.body["copied"], true);
    let target_db = moved_dir.join("invoice-manager.db");
    assert!(target_db.exists());

    let config_text = fs::read_to_string(env.db.dir.join("config.json")).unwrap();
    assert!(config_text.contains(r#""dataDir": "moved-data""#));

    let boot1 = ctx.handle("GET", "/api/bootstrap", None).unwrap();
    assert_eq!(boot1.body["configuredDataDir"], "moved-data");
    assert_eq!(boot1.body["configuredResolvedDataDir"], moved_dir.to_string_lossy().as_ref());
    assert_eq!(boot1.body["activeDataDir"], env.db.dir.to_string_lossy().as_ref());
    assert_eq!(boot1.body["dataFile"], env.db.db_path.to_string_lossy().as_ref());

    let before = fs::metadata(&target_db).unwrap().modified().unwrap();
    let again = ctx
        .handle(
            "PUT",
            "/api/settings/data-dir",
            Some(json!({
                "dataDir": "moved-data",
                "copyCurrent": true,
            })),
        )
        .unwrap();
    assert_eq!(again.status, 200);
    assert_eq!(again.body["targetHasDatabase"], true);
    assert_eq!(again.body["copied"], false);
    assert_eq!(fs::metadata(&target_db).unwrap().modified().unwrap(), before);
}

/// 对应 `tests/reimburse.test.mjs`：「HTTP：全局餐标设置生效并反映到项目总金额」。
#[test]
fn meal_rate_setting_affects_project_total() {
    let env = TestEnv::default("meal");
    let ctx = env.ctx();

    let created = ctx
        .handle(
            "POST",
            "/api/projects",
            Some(json!({
                "name": "杭州浙大出差",
                "start_date": "2026-11-10",
                "end_date": "2026-11-12",
                "content": "会议",
            })),
        )
        .unwrap();
    let project_id = created.body["project"]["id"].as_str().unwrap().to_string();
    assert_eq!(created.body["project"]["mealCents"], 30000);
    assert_eq!(created.body["project"]["totalCents"], 30000);

    let saved = ctx
        .handle("PUT", "/api/settings/meal", Some(json!({ "meal_rate": "150.5" })))
        .unwrap();
    assert_eq!(saved.status, 200);
    assert_eq!(saved.body["settings"]["mealRateCents"], 15050);

    let boot = ctx.handle("GET", "/api/bootstrap", None).unwrap();
    assert_eq!(boot.body["settings"]["mealRateCents"], 15050);

    let summary = ctx
        .handle("GET", &format!("/api/projects/{project_id}/reimburse-summary"), None)
        .unwrap();
    assert_eq!(summary.body["meal"]["rateCents"], 15050);
    assert_eq!(summary.body["meal"]["cents"], 45150);
    assert_eq!(summary.body["total"]["totalCents"], 45150);

    let patched = ctx
        .handle(
            "PATCH",
            &format!("/api/projects/{project_id}"),
            Some(json!({ "meal_days": 2 })),
        )
        .unwrap();
    assert_eq!(patched.body["project"]["mealDaysCustom"], 2);
    assert_eq!(patched.body["project"]["mealCents"], 30100);
    assert_eq!(patched.body["project"]["totalCents"], 30100);

    let bad = ctx
        .handle("PUT", "/api/settings/meal", Some(json!({ "meal_rate": "abc" })))
        .unwrap_err();
    assert_eq!(bad.status, 400);

    let bad_days = ctx
        .handle(
            "PATCH",
            &format!("/api/projects/{project_id}"),
            Some(json!({ "meal_days": -2 })),
        )
        .unwrap_err();
    assert_eq!(bad_days.status, 400);
}

/// 对应 `tests/reimburse.test.mjs`：「HTTP：报销汇总接口与 CSV 导出」。
#[test]
fn reimburse_summary_and_csv_export() {
    let env = TestEnv::default("reimburse");
    let ctx = env.ctx();

    let created = ctx
        .handle(
            "POST",
            "/api/projects",
            Some(json!({
                "name": "杭州浙大出差",
                "start_date": "2026-11-10",
                "content": "会议",
            })),
        )
        .unwrap();
    let project_id = created.body["project"]["id"].as_str().unwrap().to_string();

    let add_item = |extra: Value| {
        let mut body = json!({ "expense_date": "2026-11-10" });
        if let (Some(dst), Some(src)) = (body.as_object_mut(), extra.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        ctx.handle("POST", &format!("/api/projects/{project_id}/items"), Some(body))
            .unwrap()
    };

    add_item(json!({ "title": "打车去紫金港", "category_id": "cat_taxi", "amount": "35.5" }));
    add_item(json!({ "title": "机票", "category_id": "cat_train_plane", "amount": "800" }));
    add_item(json!({ "title": "汉庭住宿", "category_id": "cat_hotel", "amount": "400", "nights": 2 }));
    let food = add_item(json!({ "title": "会议餐费", "category_id": "cat_food", "amount": "66" }));
    assert_eq!(food.body["item"]["reimburseCategoryName"], Value::Null);
    let food_id = food.body["item"]["id"].as_str().unwrap().to_string();

    let patched = ctx
        .handle(
            "PATCH",
            &format!("/api/items/{food_id}"),
            Some(json!({ "reimburse_category_id": "rc_luggage" })),
        )
        .unwrap();
    assert_eq!(patched.body["item"]["reimburseCategoryName"], "行李托运费");

    let summary = ctx
        .handle("GET", &format!("/api/projects/{project_id}/reimburse-summary"), None)
        .unwrap();
    assert_eq!(summary.body["ok"], true);
    let find_row = |name: &str| {
        summary.body["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap()
    };
    assert_eq!(find_row("住宿费")["nights"], 2);
    assert_eq!(find_row("行李托运费")["itemCount"], 1);
    assert_eq!(find_row("餐饮补助")["nights"], 1);
    assert_eq!(find_row("餐饮补助")["totalCents"], 10000);
    assert_eq!(summary.body["unclassified"]["itemCount"], 0);
    assert_eq!(summary.body["total"]["totalCents"], 140150);

    let bad_category = ctx
        .handle(
            "PATCH",
            &format!("/api/items/{food_id}"),
            Some(json!({ "reimburse_category_id": "not-exists" })),
        )
        .unwrap_err();
    assert_eq!(bad_category.status, 400);

    let csv_res = ctx.export_reimburse_summary_csv(&project_id).unwrap();
    let csv_path = PathBuf::from(csv_res["path"].as_str().unwrap());
    let csv_name = csv_path.file_name().unwrap().to_string_lossy();
    assert!(
        regex::Regex::new(r"报销汇总-\d{8}\.csv$")
            .unwrap()
            .is_match(&csv_name)
    );
    let csv_bytes = fs::read(&csv_path).unwrap();
    assert_eq!(&csv_bytes[..3], &[0xEF, 0xBB, 0xBF]);
    let csv_text = String::from_utf8(csv_bytes).unwrap();
    assert!(csv_text.contains("杭州浙大出差"));
    assert!(csv_text.contains("1. 车、船票"));
    assert!(csv_text.contains("6. 住宿费,2 天,400.00"));
    assert!(csv_text.contains("5. 行李托运费,1,66.00"));
    assert!(csv_text.contains("7. 餐饮补助（100.00 元/天）,1 天,100.00"));
    assert!(csv_text.contains("合计,,1401.50"));
    assert!(csv_text.contains("合计金额（大写）,壹仟肆佰零壹元伍角整,"));

    let missing = ctx.export_reimburse_summary_csv("not-exists").unwrap_err();
    assert_eq!(missing.status, 404);

    let boot = ctx.handle("GET", "/api/bootstrap", None).unwrap();
    assert_eq!(boot.body["reimbursementCategories"].as_array().unwrap().len(), 6);
}
