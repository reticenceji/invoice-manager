//! `pdf_export` 集成测试。
//!
//! 移植自 Node 版 `tests/pdf-export.test.mjs` 前三个用例（函数层面），
//! 并补充 `material_kind` 边界、EXIF 3/6/8 旋转矩阵对拍，以及透明通道/灰度 PNG 测试。

mod common;

use std::io::Cursor;

use chrono::{TimeZone, Utc};
use image::{GrayImage, ImageFormat, Luma, Rgba, RgbaImage};
use invoice_manager::material::Material;
use invoice_manager::pdf_export::{build_project_pdf, material_kind, MaterialKind};
use lopdf::content::Content;
use lopdf::{dictionary, Document, Object};

// 与 Node 版 tests/pdf-export.test.mjs 完全相同的真实夹具：32×24 红色 JPEG 与 24×16 蓝色 PNG。
const JPEG_BASE64: &str = "/9j/4AAQSkZJRgABAQAAAAAAAAD/2wBDAAYEBQYFBAYGBQYHBwYIChAKCgkJChQODwwQFxQYGBcUFhYaHSUfGhsjHBYWICwgIyYnKSopGR8tMC0oMCUoKSj/2wBDAQcHBwoIChMKChMoGhYaKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCgoKCj/wAARCAAYACADASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAb/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/8QAFgEBAQEAAAAAAAAAAAAAAAAAAAYH/8QAFBEBAAAAAAAAAAAAAAAAAAAAAP/aAAwDAQACEQMRAD8AlAE608AAAAAB/9k=";
const PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAABgAAAAQAQMAAAA26i3WAAAAA1BMVEUpgLkZ2NPWAAAADElEQVQI12NgoAwAAABAAAFmF2OwAAAAAElFTkSuQmCC";


/// 用 lopdf 生成指定尺寸列表的测试 PDF。
fn make_pdf(sizes: &[(f64, f64)]) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let mut kids = Vec::new();
    for &(w, h) in sizes {
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), Object::Real(w), Object::Real(h)],
        });
        kids.push(Object::Reference(page_id));
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => sizes.len() as i64,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("save test pdf");
    bytes
}

/// 提取 PDF 某页的 MediaBox 宽高。
fn page_size(doc: &Document, page_num: u32) -> (f64, f64) {
    let pages = doc.get_pages();
    let page_id = pages[&page_num];
    let dict = doc.get_dictionary(page_id).expect("page dict");
    let media_box = dict
        .get(b"MediaBox")
        .expect("MediaBox")
        .as_array()
        .expect("MediaBox array");
    let as_f64 = |obj: &Object| -> f64 {
        match obj {
            Object::Real(v) => *v,
            Object::Integer(v) => *v as f64,
            other => panic!("unexpected MediaBox value: {other:?}"),
        }
    };
    let x0 = as_f64(&media_box[0]);
    let y0 = as_f64(&media_box[1]);
    let x1 = as_f64(&media_box[2]);
    let y1 = as_f64(&media_box[3]);
    (x1 - x0, y1 - y0)
}

/// 在真实 JPEG 字节流（SOI 之后）注入包含指定 EXIF Orientation 的 APP1 段。
fn inject_exif_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
    assert!(jpeg.len() >= 2 && jpeg[0] == 0xFF && jpeg[1] == 0xD8);
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"MM");
    tiff.extend_from_slice(&42u16.to_be_bytes());
    tiff.extend_from_slice(&8u32.to_be_bytes());
    tiff.extend_from_slice(&1u16.to_be_bytes()); // IFD0 条目数
    tiff.extend_from_slice(&0x0112u16.to_be_bytes()); // Orientation
    tiff.extend_from_slice(&3u16.to_be_bytes()); // SHORT
    tiff.extend_from_slice(&1u32.to_be_bytes()); // count = 1
    tiff.extend_from_slice(&orientation.to_be_bytes());
    tiff.extend_from_slice(&[0, 0]);
    tiff.extend_from_slice(&0u32.to_be_bytes()); // next IFD

    let mut exif = b"Exif\0\0".to_vec();
    exif.extend_from_slice(&tiff);

    let mut out = Vec::with_capacity(jpeg.len() + exif.len() + 4);
    out.extend_from_slice(&jpeg[..2]);
    out.push(0xFF);
    out.push(0xE1);
    out.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&exif);
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// 从生成 PDF 的第 1 页内容流中提取 `cm` 矩阵的 6 个浮点数。
fn extract_first_page_cm(pdf_bytes: &[u8]) -> [f64; 6] {
    let doc = Document::load_mem(pdf_bytes).expect("load generated pdf");
    let page_id = doc.get_pages()[&1];
    let raw = doc.get_page_content(page_id);
    let content = Content::decode(&raw).expect("decode content stream");
    for op in content.operations {
        if op.operator == "cm" {
            assert_eq!(op.operands.len(), 6);
            let mut m = [0.0f64; 6];
            for (i, operand) in op.operands.iter().enumerate() {
                m[i] = match operand {
                    Object::Real(v) => *v,
                    Object::Integer(v) => *v as f64,
                    other => panic!("unexpected cm operand: {other:?}"),
                };
            }
            return m;
        }
    }
    panic!("no cm operator found in content stream");
}

#[test]
fn merges_project_pdf_png_and_jpeg_preserving_order_and_sizes() {
    let project_pdf = make_pdf(&[(200.0, 300.0), (210.0, 310.0)]);
    let png_bytes = common::decode_base64(PNG_BASE64);
    let jpeg_bytes = common::decode_base64(JPEG_BASE64);

    let materials = vec![
        Material {
            filename: "审批汇总.pdf".to_string(),
            mime: "application/pdf".to_string(),
            data: project_pdf,
        },
        Material {
            filename: "去程发票.png".to_string(),
            mime: "image/png".to_string(),
            data: png_bytes,
        },
        Material {
            filename: "返程发票.jpg".to_string(),
            mime: "image/jpeg".to_string(),
            data: jpeg_bytes,
        },
    ];

    let ts = Utc.with_ymd_and_hms(2026, 11, 12, 8, 30, 0).unwrap();
    let result = build_project_pdf("杭州浙大出差", &materials, Some(ts)).expect("build pdf");

    assert_eq!(result.page_count, 4);
    assert!(result.skipped.is_empty());
    assert!(result.bytes.starts_with(b"%PDF-"));

    let merged = Document::load_mem(&result.bytes).expect("reload merged pdf");
    assert_eq!(merged.get_pages().len(), 4);

    let (w1, h1) = page_size(&merged, 1);
    let (w2, h2) = page_size(&merged, 2);
    assert_eq!((w1.round() as i64, h1.round() as i64), (200, 300));
    assert_eq!((w2.round() as i64, h2.round() as i64), (210, 310));

    for page_num in [3, 4] {
        let (w, h) = page_size(&merged, page_num);
        assert!((w - 595.28).abs() < 0.01, "page {page_num} width={w}");
        assert!((h - 841.89).abs() < 0.01, "page {page_num} height={h}");
    }
}

#[test]
fn skips_unsupported_attachments_and_returns_skipped_list() {
    let png_bytes = common::decode_base64(PNG_BASE64);
    let materials = vec![
        Material {
            filename: "说明.txt".to_string(),
            mime: "text/plain".to_string(),
            data: "这是一个不支持的附件格式".as_bytes().to_vec(),
        },
        Material {
            filename: "酒店水单.png".to_string(),
            mime: "image/png".to_string(),
            data: png_bytes,
        },
    ];

    let result = build_project_pdf("混合材料", &materials, None).expect("build pdf");
    assert_eq!(result.page_count, 1);
    assert_eq!(result.skipped, vec!["说明.txt"]);

    let merged = Document::load_mem(&result.bytes).expect("reload merged pdf");
    assert_eq!(merged.get_pages().len(), 1);
}

#[test]
fn empty_only_unsupported_and_broken_pdf_return_expected_errors() {
    // 1. 空材料
    let err = build_project_pdf("空项目", &[], None).expect_err("empty should fail");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "pdf_export_failed");
    assert_eq!(err.message, "该项目还没有上传任何材料。");

    // 2. 只有不支持的格式（1 个）
    let only_text = vec![Material {
        filename: "备注.txt".to_string(),
        mime: "text/plain".to_string(),
        data: b"text".to_vec(),
    }];
    let err = build_project_pdf("只有文本", &only_text, None)
        .expect_err("unsupported only should fail");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "pdf_export_failed");
    assert_eq!(
        err.message,
        "没有可合并的材料：1 个附件不是 JPG/PNG/PDF 格式（备注.txt）。请先转换后重试。"
    );

    // 2b. 超过 5 个不支持的文件，验证截断文案
    let many_unsupported: Vec<Material> = (1..=6)
        .map(|i| Material {
            filename: format!("文件{i}.txt"),
            mime: "text/plain".to_string(),
            data: b"x".to_vec(),
        })
        .collect();
    let err = build_project_pdf("太多文本", &many_unsupported, None)
        .expect_err("many unsupported should fail");
    assert_eq!(
        err.message,
        "没有可合并的材料：6 个附件不是 JPG/PNG/PDF 格式（文件1.txt、文件2.txt、文件3.txt、文件4.txt、文件5.txt 等 6 个文件）。请先转换后重试。"
    );

    // 3. 损坏的 PDF
    let broken = vec![Material {
        filename: "损坏.pdf".to_string(),
        mime: "application/pdf".to_string(),
        data: "%PDF-1.4\n这根本不是合法 PDF\n%%EOF\n".as_bytes().to_vec(),
    }];
    let err = build_project_pdf("损坏文件", &broken, None).expect_err("broken pdf should fail");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "pdf_export_failed");
    assert!(
        err.message.contains("附件「损坏.pdf」无法合并："),
        "unexpected error message: {}",
        err.message
    );
}

#[test]
fn material_kind_handles_mime_params_extension_fallback_case_and_unknown() {
    let make = |filename: &str, mime: &str| Material {
        filename: filename.to_string(),
        mime: mime.to_string(),
        data: Vec::new(),
    };

    // MIME 带参数、空格与大小写
    assert_eq!(
        material_kind(&make("noext", " Application/PDF ; charset=utf-8 ")),
        Some(MaterialKind::Pdf)
    );
    assert_eq!(
        material_kind(&make("noext", "IMAGE/JPG; quality=90")),
        Some(MaterialKind::Jpeg)
    );
    assert_eq!(
        material_kind(&make("noext", "image/jpeg")),
        Some(MaterialKind::Jpeg)
    );
    assert_eq!(
        material_kind(&make("noext", "image/PNG; foo=bar")),
        Some(MaterialKind::Png)
    );

    // 无 MIME 时退回文件扩展名（大小写不敏感）
    assert_eq!(material_kind(&make("a.PDF", "")), Some(MaterialKind::Pdf));
    assert_eq!(material_kind(&make("a.JPG", "")), Some(MaterialKind::Jpeg));
    assert_eq!(material_kind(&make("a.JpEg", "")), Some(MaterialKind::Jpeg));
    assert_eq!(material_kind(&make("a.Png", "")), Some(MaterialKind::Png));

    // 未知格式与带路径分隔符的边界
    assert_eq!(material_kind(&make("说明.txt", "text/plain")), None);
    assert_eq!(material_kind(&make("dir.pdf/file", "")), None);
    assert_eq!(material_kind(&make("", "")), None);
}

#[test]
fn exif_orientation_cm_matrices_match_node_pdf_lib_reference() {
    let base_jpeg = common::decode_base64(JPEG_BASE64);

    // 以下期望矩阵来自对同一张 32×24 JPEG 运行 Node 原实现（src/pdf-export.mjs + pdf-lib）
    // 输出的平移/旋转/缩放三个 cm 矩阵相乘后的精确值：
    // - 方向 1：T(28, 218.715) * R(0°) * S(539.28, 404.46)
    // - 方向 3：T(567.28, 623.175) * R(180°) * S(539.28, 404.46)
    // - 方向 6：T(28, 780.465) * R(-90°) * S(719.04, 539.28)
    // - 方向 8：T(567.28, 61.425) * R(90°) * S(719.04, 539.28)
    let cases: &[(u16, [f64; 6])] = &[
        (1, [539.28, 0.0, 0.0, 404.46, 28.0, 218.715]),
        (3, [-539.28, 0.0, 0.0, -404.46, 567.28, 623.175]),
        (6, [0.0, -719.04, 539.28, 0.0, 28.0, 780.465]),
        (8, [0.0, 719.04, -539.28, 0.0, 567.28, 61.425]),
    ];

    for &(orientation, expected) in cases {
        let data = if orientation == 1 {
            base_jpeg.clone()
        } else {
            inject_exif_orientation(&base_jpeg, orientation)
        };
        let res = build_project_pdf(
            "旋转对拍",
            &[Material {
                filename: format!("orient_{orientation}.jpg"),
                mime: "image/jpeg".to_string(),
                data,
            }],
            None,
        )
        .expect("build rotated jpeg pdf");

        let actual = extract_first_page_cm(&res.bytes);
        for i in 0..6 {
            assert!(
                (actual[i] - expected[i]).abs() < 1e-3,
                "orientation {orientation} cm[{i}]: actual={} expected={}",
                actual[i],
                expected[i]
            );
        }
    }
}

#[test]
fn embeds_rgba_png_with_smask_and_grayscale_png_as_device_gray() {
    // 构造 8×6 带透明通道的 PNG
    let rgba_img = RgbaImage::from_fn(8, 6, |x, y| {
        Rgba([(x * 30) as u8, (y * 40) as u8, 200, if x < 4 { 128 } else { 255 }])
    });
    let mut rgba_bytes = Vec::new();
    rgba_img
        .write_to(&mut Cursor::new(&mut rgba_bytes), ImageFormat::Png)
        .expect("encode rgba png");

    // 构造 10×10 灰度 PNG
    let gray_img = GrayImage::from_fn(10, 10, |x, y| Luma([((x + y) * 12) as u8]));
    let mut gray_bytes = Vec::new();
    gray_img
        .write_to(&mut Cursor::new(&mut gray_bytes), ImageFormat::Png)
        .expect("encode gray png");

    let materials = vec![
        Material {
            filename: "透明图.png".to_string(),
            mime: "image/png".to_string(),
            data: rgba_bytes,
        },
        Material {
            filename: "灰度图.png".to_string(),
            mime: "image/png".to_string(),
            data: gray_bytes,
        },
    ];

    let res = build_project_pdf("图片格式", &materials, None).expect("build png pdf");
    assert_eq!(res.page_count, 2);

    let doc = Document::load_mem(&res.bytes).expect("reload png pdf");
    assert_eq!(doc.get_pages().len(), 2);

    // 验证第 1 页（RGBA）图像 XObject 有 SMask 且 ColorSpace 为 DeviceRGB
    let page1_id = doc.get_pages()[&1];
    let (res1, _) = doc.get_page_resources(page1_id).expect("page 1 resources");
    let xobj1 = res1
        .unwrap()
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Im0")
        .unwrap()
        .as_reference()
        .unwrap();
    let stream1 = doc.get_object(xobj1).unwrap().as_stream().unwrap();
    assert_eq!(
        stream1.dict.get(b"ColorSpace").unwrap().as_name().unwrap(),
        b"DeviceRGB"
    );
    assert!(stream1.dict.has(b"SMask"), "RGBA PNG should have /SMask");

    // 验证第 2 页（灰度）图像 XObject 无 SMask 且 ColorSpace 为 DeviceGray
    let page2_id = doc.get_pages()[&2];
    let (res2, _) = doc.get_page_resources(page2_id).expect("page 2 resources");
    let xobj2 = res2
        .unwrap()
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Im0")
        .unwrap()
        .as_reference()
        .unwrap();
    let stream2 = doc.get_object(xobj2).unwrap().as_stream().unwrap();
    assert_eq!(
        stream2.dict.get(b"ColorSpace").unwrap().as_name().unwrap(),
        b"DeviceGray"
    );
    assert!(!stream2.dict.has(b"SMask"), "Grayscale PNG should not have /SMask");
}

/// 取某页上第一个图像 XObject 的流对象（内容流里以 `/Im0` 引用）。
fn first_image_xobject(doc: &Document, page_num: u32) -> lopdf::Stream {
    let page_id = doc.get_pages()[&page_num];
    let (resources, _) = doc.get_page_resources(page_id).expect("page resources");
    let xobject = resources
        .expect("resource dict")
        .get(b"XObject")
        .expect("XObject dict")
        .as_dict()
        .expect("XObject is dict")
        .get(b"Im0")
        .expect("Im0")
        .as_reference()
        .expect("Im0 reference");
    doc.get_object(xobject).expect("image object").as_stream().expect("image stream").clone()
}

#[test]
fn cmyk_jpeg_is_embedded_with_inverted_decode_like_pdf_lib() {
    // 只含 SOI + SOF0（4 个分量）+ EOI 的最小 JPEG：嵌入时不解码图像数据，只读取段头。
    let mut cmyk = vec![0xFF, 0xD8];
    cmyk.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x14, 0x08, 0x00, 0x18, 0x00, 0x20, 0x04]);
    for id in [4u8, 1, 2, 3] {
        cmyk.extend_from_slice(&[id, 0x11, 0x00]);
    }
    cmyk.extend_from_slice(&[0xFF, 0xD9]);

    let res = build_project_pdf(
        "印刷稿",
        &[Material { filename: "印刷稿.jpg".to_string(), mime: "image/jpeg".to_string(), data: cmyk }],
        None,
    )
    .expect("build cmyk pdf");
    assert_eq!(res.page_count, 1);

    let doc = Document::load_mem(&res.bytes).expect("reload cmyk pdf");
    let stream = first_image_xobject(&doc, 1);
    assert_eq!(stream.dict.get(b"ColorSpace").unwrap().as_name().unwrap(), b"DeviceCMYK");
    assert_eq!(stream.dict.get(b"Width").unwrap().as_i64().unwrap(), 32);
    assert_eq!(stream.dict.get(b"Height").unwrap().as_i64().unwrap(), 24);
    // pdf-lib 对 CMYK 固定输出 Decode [1 0 1 0 1 0 1 0]。
    let decode: Vec<i64> = stream.dict.get(b"Decode").expect("Decode").as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
    assert_eq!(decode, vec![1, 0, 1, 0, 1, 0, 1, 0]);

    // 普通 RGB JPEG 不带 Decode。
    let doc = Document::load_mem(
        &build_project_pdf(
            "普通图",
            &[Material { filename: "a.jpg".to_string(), mime: "image/jpeg".to_string(), data: common::decode_base64(JPEG_BASE64) }],
            None,
        )
        .unwrap()
        .bytes,
    )
    .unwrap();
    let rgb = first_image_xobject(&doc, 1);
    assert_eq!(rgb.dict.get(b"ColorSpace").unwrap().as_name().unwrap(), b"DeviceRGB");
    assert!(!rgb.dict.has(b"Decode"));
}
