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

/** 报销汇总表 CSV：分类 | 单据数量/天数 | 申报金额。 */
export function buildReimburseSummaryCsv(summary) {
  const lines = [];
  const push = (cells) => lines.push(cells.map(escapeCell).join(','));
  push([`报销汇总：${summary.projectName}`, '', `导出日期 ${localDateString()}`]);
  push(['分类', '单据数量/天数', '申报金额（元）']);
  for (const row of summary.rows) {
    const name =
      row.kind === 'meal'
        ? `${row.label}. ${row.name}（${(row.mealRateCents / 100).toFixed(2)} 元/天）`
        : `${row.label}. ${row.name}`;
    push([
      name,
      row.countMode === 'days' ? `${row.nights} 天` : String(row.itemCount),
      (row.totalCents / 100).toFixed(2),
    ]);
  }
  if (summary.unclassified.itemCount > 0) {
    push(['未分类', String(summary.unclassified.itemCount), (summary.unclassified.totalCents / 100).toFixed(2)]);
  }
  push(['合计', '', (summary.total.totalCents / 100).toFixed(2)]);
  push(['合计金额（大写）', summary.total.totalAmountWords ?? '', '']);
  return `\uFEFF${lines.join('\r\n')}\r\n`;
}
