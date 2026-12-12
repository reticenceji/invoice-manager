//! 概览汇总里相对 1.x 有意改动的字段（见 tests/parity_api.rs 的说明）。
//!
//! 2.0.1 起，“概览”（`/api/dashboard`）的待报销金额与本月支出计入了项目的餐饮补助
//!（1.x 只汇总条目金额）。这是产品行为上的修正，不是移植误差：规则在
//! `repo::dashboard`，用例在 `tests/repo_search_dashboard.rs`。
//! 与 1.x 录制结果对拍时跳过这几个字段，其余内容仍须完全一致。

/// 有意改动的汇总字段。
pub const DASHBOARD_FIELDS_CHANGED_IN_2_0_1: [&str; 4] = [
    "pendingAmountCents",
    "pendingMealCents",
    "monthSpentCents",
    "monthMealCents",
];

/// 从一份概览响应里去掉有意改动的字段（原地修改）。
pub fn without_changed_dashboard_fields(value: &mut serde_json::Value) {
    if let Some(summary) = value.get_mut("summary").and_then(serde_json::Value::as_object_mut) {
        for key in DASHBOARD_FIELDS_CHANGED_IN_2_0_1 {
            summary.remove(key);
        }
    }
}
