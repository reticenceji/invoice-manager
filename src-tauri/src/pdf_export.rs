//! 项目附件合并导出为单个 PDF。
//!
//! 对应 Node 版 `src/pdf-export.mjs`：
//! - 支持 PDF（保留原页面尺寸与内容）、JPEG（原始字节按 `/DCTDecode` 嵌入，不重新编码）
//!   与 PNG（解码后按 `/FlateDecode` 嵌入，带透明通道时生成 `/SMask`）。
//! - 不支持的格式会被跳过并记录在 `ProjectPdf::skipped` 中。

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use image::{DynamicImage, ImageFormat};
use lopdf::content::{Content, Operation};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream, StringFormat};

use crate::error::{AppError, AppResult};
use crate::jpeg::jpeg_orientation;
use crate::material::Material;

const A4_WIDTH: f64 = 595.28;
const A4_HEIGHT: f64 = 841.89;
const PAGE_MARGIN: f64 = 28.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialKind {
    Pdf,
    Jpeg,
    Png,
}

#[derive(Debug)]
pub struct ProjectPdf {
    pub bytes: Vec<u8>,
    pub page_count: usize,
    pub skipped: Vec<String>,
}

/// 对应 Node 版 `badExport(message)`。
fn bad_export(message: impl Into<String>) -> AppError {
    AppError::new(message, 400, "pdf_export_failed")
}

/// 对应 Node 版 `extensionOf(filename)`：取最后一个点之后且不含路径分隔符的扩展名并转小写。
fn extension_of(filename: &str) -> String {
    let Some(dot) = filename.rfind('.') else {
        return String::new();
    };
    let ext = &filename[dot + 1..];
    if ext.is_empty() || ext.contains('/') || ext.contains('\\') {
        return String::new();
    }
    ext.to_ascii_lowercase()
}

/// 对应 Node 版 `materialKind(material)`：
/// 按 MIME（缺失时退回文件扩展名）判断附件如何嵌入 PDF；不支持的格式返回 `None`。
pub fn material_kind(material: &Material) -> Option<MaterialKind> {
    let mime = material
        .mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let ext = extension_of(&material.filename);

    if mime == "application/pdf" || ext == "pdf" {
        return Some(MaterialKind::Pdf);
    }
    if mime == "image/jpeg" || mime == "image/jpg" || ext == "jpg" || ext == "jpeg" {
        return Some(MaterialKind::Jpeg);
    }
    if mime == "image/png" || ext == "png" {
        return Some(MaterialKind::Png);
    }
    None
}

/// 对应 Node 版 `formatNames(names, limit = 5)`。
fn format_names(names: &[String], limit: usize) -> String {
    let shown: Vec<&str> = names.iter().take(limit).map(String::as_str).collect();
    let joined = shown.join("、");
    if names.len() > limit {
        format!("{joined} 等 {} 个文件", names.len())
    } else {
        joined
    }
}

/// 把文本编码为 PDF Info 字典字符串：纯 ASCII 用字面串，含非 ASCII 字符用 UTF-16BE + BOM 十六进制串。
fn pdf_text_string(text: &str) -> Object {
    if text.is_ascii() {
        return Object::string_literal(text);
    }
    let mut bytes = Vec::with_capacity(2 + text.len() * 2);
    bytes.push(0xFE);
    bytes.push(0xFF);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    Object::String(bytes, StringFormat::Hexadecimal)
}

/// 格式化为 PDF 日期字符串（UTC）：`D:YYYYMMDDHHmmSSZ`。
fn pdf_date_string(dt: DateTime<Utc>) -> Object {
    Object::string_literal(dt.format("D:%Y%m%d%H%M%SZ").to_string())
}

/// 解析 JPEG 的 SOF 段，提取宽、高、位深与颜色分量数，避免重新编码。
struct JpegHeader {
    width: u16,
    height: u16,
    precision: u8,
    components: u8,
}

fn parse_jpeg_header(data: &[u8]) -> Result<JpegHeader, String> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err("不是有效的 JPEG 文件".to_string());
    }
    let mut offset = 2usize;
    while offset < data.len() {
        // 跳过段前填充的 0xFF 字节
        while offset < data.len() && data[offset] != 0xFF {
            offset += 1;
        }
        while offset < data.len() && data[offset] == 0xFF {
            offset += 1;
        }
        if offset >= data.len() {
            break;
        }
        let marker = data[offset];
        offset += 1;

        // 无长度字段的标记：SOI、TEM、RSTn
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        // 到图像数据或文件结尾仍未遇到 SOF
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if offset + 2 > data.len() {
            break;
        }
        let length = u16::from_be_bytes([data[offset], data[offset + 1]]) as usize;
        if length < 2 || offset + length > data.len() {
            return Err("JPEG 段长度无效".to_string());
        }

        // SOF0..=SOF3, SOF5..=SOF7, SOF9..=SOF11, SOF13..=SOF15
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            if length < 8 {
                return Err("JPEG SOF 段过短".to_string());
            }
            let precision = data[offset + 2];
            let height = u16::from_be_bytes([data[offset + 3], data[offset + 4]]);
            let width = u16::from_be_bytes([data[offset + 5], data[offset + 6]]);
            let components = data[offset + 7];
            if width == 0 || height == 0 {
                return Err("JPEG 尺寸无效".to_string());
            }
            return Ok(JpegHeader {
                width,
                height,
                precision,
                components,
            });
        }
        offset += length;
    }
    Err("无法在 JPEG 中找到图像尺寸信息（SOF）".to_string())
}

/// 把 JPEG 原始字节作为 `/DCTDecode` 图像 XObject 写入文档，返回 `(image_id, width, height)`。
fn embed_jpeg(doc: &mut Document, data: &[u8]) -> Result<(ObjectId, f64, f64), String> {
    let header = parse_jpeg_header(data)?;
    let color_space = match header.components {
        1 => "DeviceGray",
        3 => "DeviceRGB",
        4 => "DeviceCMYK",
        n => return Err(format!("不支持的 JPEG 颜色分量数：{n}")),
    };
    let mut dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Image",
        "Width" => i64::from(header.width),
        "Height" => i64::from(header.height),
        "ColorSpace" => color_space,
        "BitsPerComponent" => i64::from(header.precision),
        "Filter" => "DCTDecode",
    };
    // 与 pdf-lib 一致：CMYK JPEG 固定带 /Decode 反转数组（四个分量都取反）。
    if header.components == 4 {
        dict.set(
            "Decode",
            Object::Array(
                [1i64, 0, 1, 0, 1, 0, 1, 0]
                    .into_iter()
                    .map(Object::from)
                    .collect(),
            ),
        );
    }
    let stream = Stream::new(dict, data.to_vec());
    let image_id = doc.add_object(stream);
    Ok((image_id, f64::from(header.width), f64::from(header.height)))
}

/// 解码 PNG 并以 `/FlateDecode` 嵌入文档；带透明通道时额外生成 `/SMask`。
fn embed_png(doc: &mut Document, data: &[u8]) -> Result<(ObjectId, f64, f64), String> {
    let img = image::load_from_memory_with_format(data, ImageFormat::Png)
        .map_err(|e| format!("PNG 解码失败：{e}"))?;

    let (width, height, color_space, color_bytes, alpha_bytes): (
        u32,
        u32,
        &'static str,
        Vec<u8>,
        Option<Vec<u8>>,
    ) = match img {
        DynamicImage::ImageLuma8(buf) => {
            let (w, h) = buf.dimensions();
            (w, h, "DeviceGray", buf.into_raw(), None)
        }
        DynamicImage::ImageLuma16(_) => {
            let buf = img.to_luma8();
            let (w, h) = buf.dimensions();
            (w, h, "DeviceGray", buf.into_raw(), None)
        }
        DynamicImage::ImageLumaA8(_) | DynamicImage::ImageLumaA16(_) => {
            let buf = img.to_luma_alpha8();
            let (w, h) = buf.dimensions();
            let raw = buf.into_raw();
            let mut luma = Vec::with_capacity(raw.len() / 2);
            let mut alpha = Vec::with_capacity(raw.len() / 2);
            for &[l, a] in raw.as_chunks::<2>().0 {
                luma.push(l);
                alpha.push(a);
            }
            (w, h, "DeviceGray", luma, Some(alpha))
        }
        DynamicImage::ImageRgb8(buf) => {
            let (w, h) = buf.dimensions();
            (w, h, "DeviceRGB", buf.into_raw(), None)
        }
        DynamicImage::ImageRgb16(_) | DynamicImage::ImageRgb32F(_) => {
            let buf = img.to_rgb8();
            let (w, h) = buf.dimensions();
            (w, h, "DeviceRGB", buf.into_raw(), None)
        }
        _ => {
            let buf = img.to_rgba8();
            let (w, h) = buf.dimensions();
            let raw = buf.into_raw();
            let mut rgb = Vec::with_capacity((raw.len() / 4) * 3);
            let mut alpha = Vec::with_capacity(raw.len() / 4);
            for &[r, g, b, a] in raw.as_chunks::<4>().0 {
                rgb.push(r);
                rgb.push(g);
                rgb.push(b);
                alpha.push(a);
            }
            (w, h, "DeviceRGB", rgb, Some(alpha))
        }
    };

    if width == 0 || height == 0 {
        return Err("PNG 尺寸无效".to_string());
    }

    let smask_id = if let Some(alpha) = alpha_bytes {
        let smask_dict = dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => i64::from(width),
            "Height" => i64::from(height),
            "ColorSpace" => "DeviceGray",
            "BitsPerComponent" => 8,
        };
        let mut smask_stream = Stream::new(smask_dict, alpha);
        smask_stream
            .compress()
            .map_err(|e| format!("压缩 PNG 透明通道失败：{e}"))?;
        Some(doc.add_object(smask_stream))
    } else {
        None
    };

    let mut img_dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Image",
        "Width" => i64::from(width),
        "Height" => i64::from(height),
        "ColorSpace" => color_space,
        "BitsPerComponent" => 8,
    };
    if let Some(id) = smask_id {
        img_dict.set("SMask", id);
    }

    let mut img_stream = Stream::new(img_dict, color_bytes);
    img_stream
        .compress()
        .map_err(|e| format!("压缩 PNG 图像数据失败：{e}"))?;
    let image_id = doc.add_object(img_stream);
    Ok((image_id, f64::from(width), f64::from(height)))
}

/// 对应 Node 版 `drawImageOnA4(page, image, orientation)`：
/// 在 A4 页面四周留 28pt 边距的区域内等比缩放、居中，并按 EXIF 方向计算 PDF `cm` 变换矩阵。
///
/// PDF 图像 XObject 默认绘制在 `[0, 1] × [0, 1]` 单位正方形上；
/// Node 版 pdf-lib 依次输出平移 `(x, y)`、旋转 `rotate`、缩放 `(width, height)` 三个 `cm`，
/// 合并为单个矩阵即 `[w*cos, w*sin, -h*sin, h*cos, x, y]`。
fn image_a4_cm_matrix(img_w: f64, img_h: f64, orientation: u16) -> [f64; 6] {
    let box_width = A4_WIDTH - PAGE_MARGIN * 2.0;
    let box_height = A4_HEIGHT - PAGE_MARGIN * 2.0;
    // EXIF 5-8 表示需要旋转 90°，显示宽高互换。
    let (disp_w, disp_h) = if orientation >= 5 {
        (img_h, img_w)
    } else {
        (img_w, img_h)
    };
    let scale = (box_width / disp_w).min(box_height / disp_h);
    let display_width = disp_w * scale;
    let display_height = disp_h * scale;
    let left = (A4_WIDTH - display_width) / 2.0;
    let bottom = (A4_HEIGHT - display_height) / 2.0;

    let width = img_w * scale;
    let height = img_h * scale;

    match orientation {
        // rotate = 180°: cos = -1, sin = 0
        3 | 4 => [-width, 0.0, 0.0, -height, left + width, bottom + height],
        // rotate = -90°: cos = 0, sin = -1
        5 | 6 => [0.0, -width, height, 0.0, left, bottom + width],
        // rotate = 90°: cos = 0, sin = 1
        7 | 8 => [0.0, width, -height, 0.0, left + height, bottom],
        // rotate = 0°: cos = 1, sin = 0
        _ => [width, 0.0, 0.0, height, left, bottom],
    }
}

/// 对应 Node 版 `appendImage(pdf, material, kind)`：新建 A4 页并绘制图片。
fn append_image(
    doc: &mut Document,
    pages_id: ObjectId,
    material: &Material,
    kind: MaterialKind,
) -> Result<ObjectId, String> {
    let (image_id, img_w, img_h) = match kind {
        MaterialKind::Jpeg => embed_jpeg(doc, &material.data)?,
        MaterialKind::Png => embed_png(doc, &material.data)?,
        MaterialKind::Pdf => unreachable!(),
    };
    let orientation = if kind == MaterialKind::Jpeg {
        jpeg_orientation(&material.data)
    } else {
        1
    };

    let [a, b, c, d, e, f] = image_a4_cm_matrix(img_w, img_h, orientation);
    let content = Content {
        operations: vec![
            Operation::new("q", vec![]),
            Operation::new(
                "cm",
                vec![
                    Object::Real(a),
                    Object::Real(b),
                    Object::Real(c),
                    Object::Real(d),
                    Object::Real(e),
                    Object::Real(f),
                ],
            ),
            Operation::new("Do", vec![Object::Name(b"Im0".to_vec())]),
            Operation::new("Q", vec![]),
        ],
    };
    let encoded = content
        .encode()
        .map_err(|err| format!("生成页面内容流失败：{err}"))?;
    let mut content_stream = Stream::new(dictionary! {}, encoded);
    let _ = content_stream.compress();
    let content_id = doc.add_object(content_stream);

    let resources = dictionary! {
        "XObject" => dictionary! {
            "Im0" => image_id,
        },
    };
    let page_dict = dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![
            Object::Real(0.0),
            Object::Real(0.0),
            Object::Real(A4_WIDTH),
            Object::Real(A4_HEIGHT),
        ],
        "Resources" => resources,
        "Contents" => content_id,
    };
    Ok(doc.add_object(page_dict))
}

/// 沿源 PDF 的 `/Parent` 链向上查找可继承的页面属性（如 `MediaBox`、`Resources`、`Rotate`）。
fn resolve_inherited_page_attr(source: &Document, page_id: ObjectId, key: &[u8]) -> Option<Object> {
    let mut current = Some(page_id);
    let mut visited = HashSet::new();
    while let Some(id) = current {
        if !visited.insert(id) {
            break;
        }
        let Ok(dict) = source.get_dictionary(id) else {
            break;
        };
        if let Ok(val) = dict.get(key) {
            return Some(val.clone());
        }
        current = dict.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
    }
    None
}

/// 递归收集对象中引用的所有间接对象 ID（跳过字典中的 `Parent` 键，避免拖入源文档的 Pages 树）。
fn collect_referenced_ids(
    source: &Document,
    obj: &Object,
    visited: &mut HashSet<ObjectId>,
    order: &mut Vec<ObjectId>,
) {
    match obj {
        Object::Reference(id) => {
            if visited.insert(*id) {
                order.push(*id);
                if let Ok(target) = source.get_object(*id) {
                    collect_referenced_ids(source, target, visited, order);
                }
            }
        }
        Object::Array(arr) => {
            for item in arr {
                collect_referenced_ids(source, item, visited, order);
            }
        }
        Object::Dictionary(dict) => {
            for (k, v) in dict.iter() {
                if k == b"Parent" {
                    continue;
                }
                collect_referenced_ids(source, v, visited, order);
            }
        }
        Object::Stream(stream) => {
            for (k, v) in stream.dict.iter() {
                if k == b"Parent" {
                    continue;
                }
                collect_referenced_ids(source, v, visited, order);
            }
        }
        _ => {}
    }
}

/// 深拷贝对象，并将所有间接引用按 `id_map` 重映射为目标文档的新 ID。
fn remap_object(obj: &Object, id_map: &HashMap<ObjectId, ObjectId>) -> Object {
    match obj {
        Object::Reference(old_id) => id_map
            .get(old_id)
            .copied()
            .map(Object::Reference)
            .unwrap_or(Object::Null),
        Object::Array(arr) => Object::Array(arr.iter().map(|i| remap_object(i, id_map)).collect()),
        Object::Dictionary(dict) => {
            let mut new_dict = Dictionary::new();
            for (k, v) in dict.iter() {
                new_dict.set(k.clone(), remap_object(v, id_map));
            }
            Object::Dictionary(new_dict)
        }
        Object::Stream(stream) => {
            let mut new_dict = Dictionary::new();
            for (k, v) in stream.dict.iter() {
                new_dict.set(k.clone(), remap_object(v, id_map));
            }
            Object::Stream(Stream {
                dict: new_dict,
                content: stream.content.clone(),
                allows_compression: stream.allows_compression,
                start_position: None,
            })
        }
        other => other.clone(),
    }
}

/// 对应 Node 版 `appendPdf(pdf, material)`：读取源 PDF 并按原尺寸追加全部页面。
fn append_pdf(
    doc: &mut Document,
    pages_id: ObjectId,
    material: &Material,
) -> Result<Vec<ObjectId>, String> {
    let source = Document::load_mem(&material.data).map_err(|e| e.to_string())?;
    if source.is_encrypted() {
        return Err("PDF is encrypted".to_string());
    }

    let source_page_ids: Vec<ObjectId> = source.get_pages().into_values().collect();
    if source_page_ids.is_empty() {
        return Err("PDF 中没有页面".to_string());
    }

    // 先为每页展平可能从父级 Pages 继承的关键属性，避免脱离原树后丢失页面尺寸或资源。
    let mut patched_pages: HashMap<ObjectId, Dictionary> = HashMap::new();
    for &page_id in &source_page_ids {
        let mut dict = source
            .get_dictionary(page_id)
            .map_err(|e| format!("读取页面字典失败：{e}"))?
            .clone();
        for key in [
            b"MediaBox".as_slice(),
            b"CropBox".as_slice(),
            b"Resources".as_slice(),
            b"Rotate".as_slice(),
        ] {
            if !dict.has(key) {
                if let Some(inherited) = resolve_inherited_page_attr(&source, page_id, key) {
                    dict.set(key.to_vec(), inherited);
                }
            }
        }
        patched_pages.insert(page_id, dict);
    }

    // 收集所有页面及其依赖对象（不沿 Parent 向上爬）。
    let mut visited = HashSet::new();
    let mut order = Vec::new();
    for &page_id in &source_page_ids {
        if visited.insert(page_id) {
            order.push(page_id);
        }
        if let Some(dict) = patched_pages.get(&page_id) {
            collect_referenced_ids(&source, &Object::Dictionary(dict.clone()), &mut visited, &mut order);
        }
    }

    // 为收集到的所有对象在目标文档中分配新 ID。
    let mut id_map = HashMap::with_capacity(order.len());
    for &old_id in &order {
        id_map.insert(old_id, doc.new_object_id());
    }

    // 重映射并写入目标文档。
    for &old_id in &order {
        let new_id = id_map[&old_id];
        if let Some(page_dict) = patched_pages.get(&old_id) {
            let mut remapped = match remap_object(&Object::Dictionary(page_dict.clone()), &id_map) {
                Object::Dictionary(d) => d,
                _ => unreachable!(),
            };
            remapped.set("Parent", pages_id);
            doc.objects.insert(new_id, Object::Dictionary(remapped));
        } else if let Ok(obj) = source.get_object(old_id) {
            let remapped = remap_object(obj, &id_map);
            doc.objects.insert(new_id, remapped);
        }
    }

    Ok(source_page_ids.iter().map(|id| id_map[id]).collect())
}

/// 对应 Node 版 `buildProjectPdf({ project, materials, generatedAt })`；
/// `project_name` 即 `project?.name`。
pub fn build_project_pdf(
    project_name: &str,
    materials: &[Material],
    generated_at: Option<DateTime<Utc>>,
) -> AppResult<ProjectPdf> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let mut page_ids: Vec<ObjectId> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();

    for material in materials {
        let Some(kind) = material_kind(material) else {
            let name = if material.filename.is_empty() {
                "未命名文件".to_string()
            } else {
                material.filename.clone()
            };
            skipped.push(name);
            continue;
        };

        let result = match kind {
            MaterialKind::Pdf => append_pdf(&mut doc, pages_id, material),
            MaterialKind::Jpeg | MaterialKind::Png => {
                append_image(&mut doc, pages_id, material, kind).map(|id| vec![id])
            }
        };

        match result {
            Ok(ids) => page_ids.extend(ids),
            Err(err_msg) => {
                let detail = if err_msg.to_ascii_lowercase().contains("encrypted") {
                    "PDF 已加密，无法读取"
                } else {
                    err_msg.as_str()
                };
                return Err(bad_export(format!(
                    "附件「{}」无法合并：{detail}",
                    material.filename
                )));
            }
        }
    }

    let page_count = page_ids.len();
    if page_count == 0 {
        if !skipped.is_empty() {
            return Err(bad_export(format!(
                "没有可合并的材料：{} 个附件不是 JPG/PNG/PDF 格式（{}）。请先转换后重试。",
                skipped.len(),
                format_names(&skipped, 5),
            )));
        }
        return Err(bad_export("该项目还没有上传任何材料。"));
    }

    let kids: Vec<Object> = page_ids.iter().map(|&id| Object::Reference(id)).collect();
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => page_count as i64,
        }),
    );

    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);

    let title_prefix = if project_name.is_empty() {
        "项目"
    } else {
        project_name
    };
    let timestamp = generated_at.unwrap_or_else(Utc::now);
    let info_id = doc.add_object(dictionary! {
        "Title" => pdf_text_string(&format!("{title_prefix} 报销材料")),
        "Creator" => pdf_text_string("发票报销管家"),
        "Producer" => pdf_text_string("发票报销管家"),
        "CreationDate" => pdf_date_string(timestamp),
        "ModDate" => pdf_date_string(timestamp),
    });
    doc.trailer.set("Info", info_id);

    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)
        .map_err(|e| bad_export(format!("生成 PDF 失败：{e}")))?;

    Ok(ProjectPdf {
        bytes,
        page_count,
        skipped,
    })
}
