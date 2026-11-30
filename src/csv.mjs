import { localDateString } from './config.mjs';

const HEADERS = [
  '项目',
  '项目开始',
  '项目结束',
  '条目',
  '类别',
  '发生日期',
  '金额（元）',
  '商户/收款方',
  '发票号',
  '报销状态',
  '凭据进度',
  '缺失凭据',
  '备注',
];

const STATUS_LABELS = {
  pending: '待报销',
  submitted: '已提交',
  reimbursed: '已报销',
};

function escapeCell(value) {
  const text = value === null || value === undefined ? '' : String(value);
  if (/[",\r\n]/.test(text)) return `"${text.replace(/"/g, '""')}"`;
  return text;
}

/** 生成 Excel 可直接打开的 CSV（带 BOM）。 */
export function buildCsv(rows) {
  const lines = [HEADERS.map(escapeCell).join(',')];
  for (const row of rows) {
    lines.push(
      [
        row.projectName,
        row.projectStartDate,
        row.projectEndDate,
        row.title,
        row.categoryName,
        row.expenseDate,
        row.amountCents === null || row.amountCents === undefined ? '' : (row.amountCents / 100).toFixed(2),
        row.payee,
        row.invoiceNo,
        STATUS_LABELS[row.reimburseStatus] ?? row.reimburseStatus,
        `${row.reqDone ?? 0}/${row.reqRequired ?? 0}`,
        (row.missingNames ?? []).join('、'),
        row.note,
      ]
        .map(escapeCell)
        .join(','),
    );
  }
  return `\uFEFF${lines.join('\r\n')}\r\n`;
}

export function csvFilename(date = new Date()) {
  return `发票报销清单-${localDateString(date).replace(/-/g, '')}.csv`;
}
