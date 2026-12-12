//! 附件内容：数据库里的一条附件（含二进制），主要供 PDF 导出使用。
//!
//! 对应 Node 版 `repo.listProjectMaterials()` 返回的行（`{ filename, mime, data }`）。

#[derive(Debug, Clone)]
pub struct Material {
    pub filename: String,
    pub mime: String,
    pub data: Vec<u8>,
}
