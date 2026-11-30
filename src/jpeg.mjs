/**
 * 读取 JPEG 的 EXIF 方向（1-8），用于在 PDF 里把手机照片摆正。
 * 只解析 APP1/Exif/IFD0 中的 Orientation 标签；解析失败时返回 1（正常方向）。
 */
export function jpegOrientation(buffer) {
  if (!Buffer.isBuffer(buffer) || buffer.length < 4) return 1;
  if (buffer[0] !== 0xff || buffer[1] !== 0xd8) return 1;

  let offset = 2;
  while (offset + 4 <= buffer.length) {
    if (buffer[offset] !== 0xff) {
      offset += 1;
      continue;
    }
    const marker = buffer[offset + 1];
    // 无长度字段的标记：SOI、TEM、RSTn。
    if (marker === 0xd8 || marker === 0x01 || (marker >= 0xd0 && marker <= 0xd7)) {
      offset += 2;
      continue;
    }
    // 到图像数据或文件结尾，后面不会再有 APP1。
    if (marker === 0xda || marker === 0xd9) break;
    if (offset + 4 > buffer.length) break;
    const length = buffer.readUInt16BE(offset + 2);
    if (length < 2 || offset + 2 + length > buffer.length) break;
    if (marker === 0xe1) {
      const orientation = readExifOrientation(buffer.subarray(offset + 4, offset + 2 + length));
      if (orientation) return orientation;
    }
    offset += 2 + length;
  }
  return 1;
}

function readExifOrientation(segment) {
  if (segment.length < 14) return 0;
  if (segment.toString('latin1', 0, 6) !== 'Exif\0\0') return 0;
  const tiff = segment.subarray(6);
  const little = tiff[0] === 0x49 && tiff[1] === 0x49;
  const big = tiff[0] === 0x4d && tiff[1] === 0x4d;
  if (!little && !big) return 0;

  const u16 = (at) => (little ? tiff.readUInt16LE(at) : tiff.readUInt16BE(at));
  const u32 = (at) => (little ? tiff.readUInt32LE(at) : tiff.readUInt32BE(at));

  if (u16(2) !== 42) return 0;
  const ifdOffset = u32(4);
  if (ifdOffset + 2 > tiff.length) return 0;

  const count = u16(ifdOffset);
  for (let i = 0; i < count; i += 1) {
    const entry = ifdOffset + 2 + i * 12;
    if (entry + 12 > tiff.length) break;
    if (u16(entry) === 0x0112) {
      // type=SHORT、count=1 时，值存放在 12 字节条目的第 8-9 字节。
      const value = u16(entry + 8);
      return value >= 1 && value <= 8 ? value : 0;
    }
  }
  return 0;
}
