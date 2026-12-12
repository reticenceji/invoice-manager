//! 读取 JPEG 的 EXIF 方向（1-8），用于在 PDF 里把手机照片摆正。
//! 只解析 APP1/Exif/IFD0 中的 Orientation 标签；解析失败时返回 1（正常方向）。
//! 对应 Node 版 `src/jpeg.mjs`。

/// 读取 JPEG 的 EXIF 方向（1-8）；不是 JPEG 或解析不了时返回 1。
pub fn jpeg_orientation(buffer: &[u8]) -> u16 {
    if buffer.len() < 4 {
        return 1;
    }
    if buffer[0] != 0xff || buffer[1] != 0xd8 {
        return 1;
    }

    let read_u16_be = |at: usize| -> u16 { u16::from_be_bytes([buffer[at], buffer[at + 1]]) };

    let mut offset = 2usize;
    while offset + 4 <= buffer.len() {
        if buffer[offset] != 0xff {
            offset += 1;
            continue;
        }
        let marker = buffer[offset + 1];
        // 无长度字段的标记：SOI、TEM、RSTn。
        if marker == 0xd8 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            offset += 2;
            continue;
        }
        // 到图像数据或文件结尾，后面不会再有 APP1。
        if marker == 0xda || marker == 0xd9 {
            break;
        }
        if offset + 4 > buffer.len() {
            break;
        }
        let length = read_u16_be(offset + 2) as usize;
        if length < 2 || offset + 2 + length > buffer.len() {
            break;
        }
        if marker == 0xe1 {
            let orientation = read_exif_orientation(&buffer[offset + 4..offset + 2 + length]);
            if orientation != 0 {
                return orientation;
            }
        }
        offset += 2 + length;
    }
    1
}

fn read_exif_orientation(segment: &[u8]) -> u16 {
    if segment.len() < 14 {
        return 0;
    }
    if &segment[..6] != b"Exif\0\0" {
        return 0;
    }
    let tiff = &segment[6..];
    let little = tiff[0] == 0x49 && tiff[1] == 0x49;
    let big = tiff[0] == 0x4d && tiff[1] == 0x4d;
    if !little && !big {
        return 0;
    }

    let u16_at = |at: usize| -> u16 {
        if little {
            u16::from_le_bytes([tiff[at], tiff[at + 1]])
        } else {
            u16::from_be_bytes([tiff[at], tiff[at + 1]])
        }
    };
    let u32_at = |at: usize| -> u32 {
        let bytes = [tiff[at], tiff[at + 1], tiff[at + 2], tiff[at + 3]];
        if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }
    };

    if u16_at(2) != 42 {
        return 0;
    }
    let ifd_offset = u32_at(4) as usize;
    if ifd_offset + 2 > tiff.len() {
        return 0;
    }

    let count = u16_at(ifd_offset);
    for i in 0..count {
        let entry = ifd_offset + 2 + i as usize * 12;
        if entry + 12 > tiff.len() {
            break;
        }
        if u16_at(entry) == 0x0112 {
            // type=SHORT、count=1 时，值存放在 12 字节条目的第 8-9 字节。
            let value = u16_at(entry + 8);
            return if (1..=8).contains(&value) { value } else { 0 };
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::jpeg_orientation;

    /// 构造一个带 EXIF Orientation 的最小 JPEG（SOI + APP1 + SOS）。
    fn jpeg_with_orientation(little: bool, orientation: Option<u16>) -> Vec<u8> {
        let u16b = |v: u16| -> Vec<u8> {
            if little { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() }
        };
        let u32b = |v: u32| -> Vec<u8> {
            if little { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() }
        };
        let mut tiff: Vec<u8> = Vec::new();
        tiff.extend_from_slice(if little { b"II" } else { b"MM" });
        tiff.extend_from_slice(&u16b(42));
        tiff.extend_from_slice(&u32b(8));
        tiff.extend_from_slice(&u16b(u16::from(orientation.is_some())));
        if let Some(value) = orientation {
            tiff.extend_from_slice(&u16b(0x0112)); // Orientation 标签
            tiff.extend_from_slice(&u16b(3)); // SHORT
            tiff.extend_from_slice(&u32b(1)); // count = 1
            tiff.extend_from_slice(&u16b(value)); // 值（第 8-9 字节）
            tiff.extend_from_slice(&[0, 0]);
        }
        let mut exif = b"Exif\0\0".to_vec();
        exif.extend_from_slice(&tiff);

        let mut jpeg = vec![0xff, 0xd8];
        jpeg.push(0xff);
        jpeg.push(0xe1);
        jpeg.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        jpeg.extend_from_slice(&exif);
        jpeg.extend_from_slice(&[0xff, 0xda, 0x00, 0x02]);
        jpeg
    }

    #[test]
    fn not_a_jpeg_or_too_short() {
        assert_eq!(jpeg_orientation(&[]), 1);
        assert_eq!(jpeg_orientation(&[0xff]), 1);
        assert_eq!(jpeg_orientation(b"\x89PNG\r\n\x1a\n"), 1);
        assert_eq!(jpeg_orientation(&[0xff, 0xd8, 0xff, 0xd9]), 1);
    }

    #[test]
    fn reads_orientation_both_endiannesses() {
        assert_eq!(jpeg_orientation(&jpeg_with_orientation(false, Some(6))), 6);
        assert_eq!(jpeg_orientation(&jpeg_with_orientation(true, Some(3))), 3);
        assert_eq!(jpeg_orientation(&jpeg_with_orientation(false, None)), 1);
    }

    #[test]
    fn invalid_values_fall_back_to_normal() {
        // 方向 9 不在 1-8 范围内：当成本段没有方向，继续扫描后返回 1。
        assert_eq!(jpeg_orientation(&jpeg_with_orientation(false, Some(9))), 1);
    }
}
