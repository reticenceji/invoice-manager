import { PDFDocument, degrees } from './vendor/pdf-lib.mjs';
import { jpegOrientation } from './jpeg.mjs';
import { AppError } from './errors.mjs';

const A4_WIDTH = 595.28;
const A4_HEIGHT = 841.89;
const PAGE_MARGIN = 28;

function badExport(message) {
  return new AppError(message, { status: 400, code: 'pdf_export_failed' });
}

function extensionOf(filename) {
  const match = /\.([^.\\/]+)$/.exec(String(filename || ''));
  return match ? match[1].toLowerCase() : '';
}

/** 根据 MIME（缺失时退回扩展名）判断附件如何嵌入 PDF。 */
export function materialKind(material) {
  const mime = String(material?.mime || '')
    .split(';')[0]
    .trim()
    .toLowerCase();
  const ext = extensionOf(material?.filename);
  if (mime === 'application/pdf' || ext === 'pdf') return 'pdf';
  if (mime === 'image/jpeg' || mime === 'image/jpg' || ext === 'jpg' || ext === 'jpeg') return 'jpeg';
  if (mime === 'image/png' || ext === 'png') return 'png';
  return null;
}

function formatNames(names, limit = 5) {
  const shown = names.slice(0, limit).join('、');
  return names.length > limit ? `${shown} 等 ${names.length} 个文件` : shown;
}

function displaySize(image, orientation) {
  // EXIF 5-8 表示需要旋转 90°，宽高互换。
  const swapped = orientation >= 5;
  return {
    width: swapped ? image.height : image.width,
    height: swapped ? image.width : image.height,
  };
}

/**
 * 把图片画到 A4 页面上并居中，同时按 EXIF 方向旋转。
 * pdf-lib 的 rotate 以 (x, y) 为原点逆时针旋转，所以要按旋转角度反推原点。
 */
function drawImageOnA4(page, image, orientation) {
  const boxWidth = A4_WIDTH - PAGE_MARGIN * 2;
  const boxHeight = A4_HEIGHT - PAGE_MARGIN * 2;
  const display = displaySize(image, orientation);
  const scale = Math.min(boxWidth / display.width, boxHeight / display.height);
  const displayWidth = display.width * scale;
  const displayHeight = display.height * scale;
  const left = (A4_WIDTH - displayWidth) / 2;
  const bottom = (A4_HEIGHT - displayHeight) / 2;

  const width = image.width * scale;
  const height = image.height * scale;
  let x = left;
  let y = bottom;
  let rotate = 0;

  if (orientation === 3 || orientation === 4) {
    rotate = 180;
    x = left + width;
    y = bottom + height;
  } else if (orientation === 6 || orientation === 5) {
    rotate = -90;
    x = left;
    y = bottom + width;
  } else if (orientation === 8 || orientation === 7) {
    rotate = 90;
    x = left + height;
    y = bottom;
  }

  page.drawImage(image, { x, y, width, height, rotate: degrees(rotate) });
}

async function appendImage(pdf, material, kind) {
  // 必须传入独立的 Uint8Array：pdf-lib 会直接使用底层 ArrayBuffer，
  // 而 Node 的 Buffer 可能来自共享内存池（byteOffset 不为 0），导致误判文件头。
  const bytes = new Uint8Array(material.data);
  const image = kind === 'jpeg' ? await pdf.embedJpg(bytes) : await pdf.embedPng(bytes);
  const orientation = kind === 'jpeg' ? jpegOrientation(material.data) : 1;
  const page = pdf.addPage([A4_WIDTH, A4_HEIGHT]);
  drawImageOnA4(page, image, orientation);
  return 1;
}

async function appendPdf(pdf, material) {
  const source = await PDFDocument.load(new Uint8Array(material.data), { updateMetadata: false });
  const indices = source.getPageIndices();
  if (indices.length === 0) throw new Error('PDF 中没有页面');
  const pages = await pdf.copyPages(source, indices);
  for (const page of pages) pdf.addPage(page);
  return pages.length;
}

/**
 * 把一个项目的全部附件合并成一个 PDF：每个附件（或 PDF 的每一页）一页。
 * 不支持的格式会被跳过并返回在 skipped 中，由调用方提示用户。
 *
 * @returns {Promise<{bytes: Buffer, pageCount: number, skipped: string[]}>}
 */
export async function buildProjectPdf({ project, materials = [], generatedAt = new Date() } = {}) {
  const pdf = await PDFDocument.create();
  pdf.setTitle(`${project?.name || '项目'} 报销材料`);
  pdf.setCreator('发票报销管家');
  pdf.setProducer('发票报销管家');
  pdf.setCreationDate(generatedAt);
  pdf.setModificationDate(generatedAt);

  const skipped = [];
  for (const material of materials) {
    const kind = materialKind(material);
    if (!kind) {
      skipped.push(material.filename || '未命名文件');
      continue;
    }
    try {
      if (kind === 'pdf') await appendPdf(pdf, material);
      else await appendImage(pdf, material, kind);
    } catch (err) {
      const detail = /encrypted/i.test(String(err?.message))
        ? 'PDF 已加密，无法读取'
        : String(err?.message || err);
      throw badExport(`附件「${material.filename}」无法合并：${detail}`);
    }
  }

  const pageCount = pdf.getPageCount();
  if (pageCount === 0) {
    if (skipped.length > 0) {
      throw badExport(
        `没有可合并的材料：${skipped.length} 个附件不是 JPG/PNG/PDF 格式（${formatNames(skipped)}）。请先转换后重试。`,
      );
    }
    throw badExport('该项目还没有上传任何材料。');
  }

  const bytes = Buffer.from(await pdf.save());
  return { bytes, pageCount, skipped };
}
