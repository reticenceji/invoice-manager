import test from 'node:test';
import assert from 'node:assert/strict';
import { PDFDocument } from '../src/vendor/pdf-lib.mjs';
import { jpegOrientation } from '../src/jpeg.mjs';
import { postJson, startTestServer, uploadAttachment } from './helpers.mjs';

// 32×24 红色 JPEG 与 24×16 蓝色 PNG，用于真实的图片嵌入测试。
const JPEG_BYTES = Buffer.from(
  '/9j/4AAQSkZJRgABAQAAAAAAAAD/2wBDAAYEBQYFBAYGBQYHBwYIChAKCgkJChQODwwQFxQYGBcUFhYaHSUfGhsjHBYWICwgIyYnKSopGR8tMC0oMCUoKSj/2wBDAQcHBwoIChMKChMoGhYaKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCj/wAARCAAYACADASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAb/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/8QAFgEBAQEAAAAAAAAAAAAAAAAAAAYH/8QAFBEBAAAAAAAAAAAAAAAAAAAAAP/aAAwDAQACEQMRAD8AlAE608AAAAAB/9k=',
  'base64',
);
const PNG_BYTES = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAABgAAAAQAQMAAAA26i3WAAAAA1BMVEUpgLkZ2NPWAAAADElEQVQI12NgoAwAAABAAAFmF2OwAAAAAElFTkSuQmCC',
  'base64',
);

async function makePdf(sizes) {
  const pdf = await PDFDocument.create();
  for (const [width, height] of sizes) pdf.addPage([width, height]);
  return Buffer.from(await pdf.save());
}

async function fetchExport(base, projectId) {
  return fetch(`${base}/api/projects/${projectId}/export.pdf`);
}

function skippedNamesFrom(res) {
  return JSON.parse(decodeURIComponent(res.headers.get('x-export-skipped-names') || '[]'));
}

test('PDF 导出：项目附件与条目附件按顺序合并，每个凭据一页', async () => {
  const s = await startTestServer();
  try {
    const created = await postJson(s.base, '/api/projects', {
      name: '杭州浙大出差',
      start_date: '2026-11-10',
      end_date: '2026-11-12',
      content: '会议出差',
    });
    const projectId = created.data.project.id;

    // 项目级附件：两页 PDF，应排在最前面。
    const projectPdf = await makePdf([
      [200, 300],
      [210, 310],
    ]);
    const projectUpload = await uploadAttachment(s.base, `/api/projects/${projectId}/attachments`, {
      filename: '审批汇总.pdf',
      mime: 'application/pdf',
      bytes: projectPdf,
    });
    assert.equal(projectUpload.status, 201);

    // 后发生日期的条目先创建，验证导出按发生日期而不是上传/创建顺序排列。
    const later = await postJson(s.base, `/api/projects/${projectId}/items`, {
      title: '返程打车',
      category_id: 'cat_taxi',
      expense_date: '2026-11-12',
    });
    const earlier = await postJson(s.base, `/api/projects/${projectId}/items`, {
      title: '去程打车',
      category_id: 'cat_taxi',
      expense_date: '2026-11-10',
    });

    await uploadAttachment(s.base, `/api/items/${later.data.item.id}/attachments`, {
      filename: '返程发票.jpg',
      mime: 'image/jpeg',
      bytes: JPEG_BYTES,
    });
    await uploadAttachment(s.base, `/api/items/${earlier.data.item.id}/attachments`, {
      filename: '去程发票.png',
      mime: 'image/png',
      bytes: PNG_BYTES,
    });

    const res = await fetchExport(s.base, projectId);
    assert.equal(res.status, 200);
    assert.match(res.headers.get('content-type'), /application\/pdf/);
    assert.equal(res.headers.get('x-export-pages'), '4');
    assert.equal(res.headers.get('x-export-skipped-count'), null);
    assert.match(res.headers.get('content-disposition'), /filename\*=UTF-8''/);
    assert.match(decodeURIComponent(res.headers.get('content-disposition')), /报销材料-\d{8}\.pdf/);

    const bytes = Buffer.from(await res.arrayBuffer());
    assert.equal(bytes.subarray(0, 5).toString('latin1'), '%PDF-');
    const merged = await PDFDocument.load(bytes);
    assert.equal(merged.getPageCount(), 4);

    // 顺序：项目 PDF 的两页 → 11-10 的 PNG（A4）→ 11-12 的 JPEG（A4）。
    const sizes = merged.getPages().map((page) => page.getSize());
    assert.deepEqual(
      sizes.slice(0, 2).map((size) => [Math.round(size.width), Math.round(size.height)]),
      [
        [200, 300],
        [210, 310],
      ],
    );
    for (const size of sizes.slice(2)) {
      assert.ok(Math.abs(size.width - 595.28) < 0.01);
      assert.ok(Math.abs(size.height - 841.89) < 0.01);
    }
  } finally {
    await s.close();
  }
});

test('PDF 导出：跳过不支持的文件并在响应头返回清单', async () => {
  const s = await startTestServer();
  try {
    const created = await postJson(s.base, '/api/projects', {
      name: '混合材料',
      start_date: '2026-11-01',
      content: '包含图片和文本',
    });
    const projectId = created.data.project.id;
    const item = await postJson(s.base, `/api/projects/${projectId}/items`, {
      title: '住宿',
      category_id: 'cat_hotel',
      expense_date: '2026-11-01',
    });

    await uploadAttachment(s.base, `/api/items/${item.data.item.id}/attachments`, {
      filename: '酒店水单.png',
      mime: 'image/png',
      bytes: PNG_BYTES,
    });
    await uploadAttachment(s.base, `/api/projects/${projectId}/attachments`, {
      filename: '说明.txt',
      mime: 'text/plain',
      bytes: Buffer.from('这是一个不支持的附件格式'),
    });

    const res = await fetchExport(s.base, projectId);
    assert.equal(res.status, 200);
    assert.equal(res.headers.get('x-export-pages'), '1');
    assert.equal(res.headers.get('x-export-skipped-count'), '1');
    assert.deepEqual(skippedNamesFrom(res), ['说明.txt']);

    const merged = await PDFDocument.load(Buffer.from(await res.arrayBuffer()));
    assert.equal(merged.getPageCount(), 1);
  } finally {
    await s.close();
  }
});

test('PDF 导出：空项目、全不支持格式、损坏 PDF 都返回可读错误', async () => {
  const s = await startTestServer();
  try {
    const empty = await postJson(s.base, '/api/projects', {
      name: '空项目',
      start_date: '2026-11-01',
      content: '没有任何附件',
    });
    const emptyRes = await fetchExport(s.base, empty.data.project.id);
    assert.equal(emptyRes.status, 400);
    assert.match((await emptyRes.json()).error.message, /还没有上传/);

    const onlyText = await postJson(s.base, '/api/projects', {
      name: '只有文本',
      start_date: '2026-11-01',
      content: '格式不支持',
    });
    await uploadAttachment(s.base, `/api/projects/${onlyText.data.project.id}/attachments`, {
      filename: '备注.txt',
      mime: 'text/plain',
      bytes: Buffer.from('text'),
    });
    const onlyTextRes = await fetchExport(s.base, onlyText.data.project.id);
    assert.equal(onlyTextRes.status, 400);
    assert.match((await onlyTextRes.json()).error.message, /没有可合并/);

    const broken = await postJson(s.base, '/api/projects', {
      name: '损坏文件',
      start_date: '2026-11-01',
      content: '损坏的 PDF',
    });
    await uploadAttachment(s.base, `/api/projects/${broken.data.project.id}/attachments`, {
      filename: '损坏.pdf',
      mime: 'application/pdf',
      bytes: Buffer.from('%PDF-1.4\n这根本不是合法 PDF\n%%EOF\n'),
    });
    const brokenRes = await fetchExport(s.base, broken.data.project.id);
    assert.equal(brokenRes.status, 400);
    assert.match((await brokenRes.json()).error.message, /损坏\.pdf/);

    const missing = await fetchExport(s.base, 'not-exists');
    assert.equal(missing.status, 404);
  } finally {
    await s.close();
  }
});

test('JPEG EXIF 方向解析：小端/大端、异常输入', () => {
  assert.equal(jpegOrientation(jpegWithExif(6, true)), 6);
  assert.equal(jpegOrientation(jpegWithExif(8, false)), 8);
  assert.equal(jpegOrientation(jpegWithExif(1, true)), 1);
  assert.equal(jpegOrientation(Buffer.from('not a jpeg')), 1);
  assert.equal(jpegOrientation(Buffer.from([0xff, 0xd8, 0xff, 0xe1, 0x00, 0x01])), 1);
});

function jpegWithExif(orientation, littleEndian) {
  const write16 = (buffer, offset, value) =>
    littleEndian ? buffer.writeUInt16LE(value, offset) : buffer.writeUInt16BE(value, offset);
  const write32 = (buffer, offset, value) =>
    littleEndian ? buffer.writeUInt32LE(value, offset) : buffer.writeUInt32BE(value, offset);

  const tiff = Buffer.alloc(8 + 2 + 12 + 4);
  tiff.write(littleEndian ? 'II' : 'MM', 0, 'latin1');
  write16(tiff, 2, 42);
  write32(tiff, 4, 8); // IFD0 偏移
  write16(tiff, 8, 1); // 条目数
  const entry = 10;
  write16(tiff, entry, 0x0112); // Orientation
  write16(tiff, entry + 2, 3); // SHORT
  write32(tiff, entry + 4, 1); // count
  write16(tiff, entry + 8, orientation);
  write32(tiff, entry + 10, 0); // 下一个 IFD

  const exif = Buffer.concat([Buffer.from('Exif\0\0', 'latin1'), tiff]);
  const app1 = Buffer.alloc(4);
  app1[0] = 0xff;
  app1[1] = 0xe1;
  app1.writeUInt16BE(exif.length + 2, 2);
  return Buffer.concat([Buffer.from([0xff, 0xd8]), app1, exif, Buffer.from([0xff, 0xd9])]);
}
