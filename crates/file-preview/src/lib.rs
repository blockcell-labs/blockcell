mod archive;
#[cfg(test)]
mod tests;

use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{Cursor, Read, Seek, SeekFrom},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

const MIB: u64 = 1024 * 1024;
const MAX_MEMBER: u64 = 32 * MIB;
type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Stat,
    Read,
    List,
    Extract,
    Sheet,
    Thumbnail,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    path: String,
    action: Action,
    entry: Option<String>,
    container: Option<String>,
    password: Option<String>,
    offset: Option<u64>,
    length: Option<u64>,
    sheet: Option<usize>,
    #[serde(skip)]
    pub cancelled: Arc<AtomicBool>,
}

pub enum Output {
    Json(Value),
    Bytes(Vec<u8>),
}

fn limited(mut input: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    input
        .by_ref()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "文件损坏或读取失败")?;
    if bytes.len() as u64 > limit {
        return Err("内容超出安全预览上限".into());
    }
    Ok(bytes)
}

fn thumbnail(data: Vec<u8>) -> Result<Output> {
    use image::{ImageFormat, ImageReader, Limits};
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|_| "图片格式无法识别")?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(12000);
    limits.max_image_height = Some(12000);
    limits.max_alloc = Some(96 * MIB);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| "不支持此图片或图片过大")?;
    let mut output = Cursor::new(Vec::new());
    image
        .thumbnail(384, 384)
        .write_to(&mut output, ImageFormat::Png)
        .map_err(|_| "缩略图生成失败")?;
    Ok(Output::Bytes(output.into_inner()))
}

fn sheet(data: Vec<u8>, request: &Request) -> Result<Output> {
    use calamine::{Data, Reader, Xls, Xlsx};
    if data.len() as u64 > 12 * MIB {
        return Err("工作簿超过 12 MiB，建议使用系统应用查看".into());
    }
    let index = request.sheet.unwrap_or_default();
    let offset = request.offset.unwrap_or_default() as usize;
    if offset > 1_048_576 {
        return Err("无效行号".into());
    }
    let mut budget = 2 * MIB as usize;
    let mut rows: Vec<Vec<String>> = Vec::new();
    if data.starts_with(b"PK") {
        archive::check_workbook(&data)?;
        let mut book = Xlsx::new(Cursor::new(data)).map_err(|_| "无法解析 XLSX 工作簿")?;
        let names = book.sheet_names();
        let name = names.get(index).ok_or("找不到工作表")?;
        let mut reader = book
            .worksheet_cells_reader(name)
            .map_err(|_| "读取工作表失败")?;
        let (mut width, mut total) = (0, 0);
        while let Some(cell) = reader.next_cell().map_err(|_| "工作表格式错误")? {
            if request.cancelled.load(Ordering::Relaxed) {
                return Err("读取已取消".into());
            }
            let (row, col) = cell.get_position();
            let (row, col) = (row as usize, col as usize);
            if row >= 1_048_576 || col >= 16384 {
                return Err("工作表超出范围".into());
            }
            total = total.max(row + 1);
            width = width.max(col + 1);
            if !(offset..offset + 200).contains(&row) || col >= 128 {
                continue;
            }
            let text: String = Data::from(cell.get_value().clone())
                .to_string()
                .chars()
                .take(4096)
                .collect();
            budget = budget.checked_sub(text.len()).ok_or("当前页文本量过大")?;
            if rows.len() <= row - offset {
                rows.resize_with(row - offset + 1, Vec::new);
            }
            let cells = &mut rows[row - offset];
            if cells.len() <= col {
                cells.resize(col + 1, String::new());
            }
            cells[col] = text;
        }
        rows.resize_with(total.saturating_sub(offset).min(200), Vec::new);
        return Ok(Output::Json(
            json!({"names":names,"rows":rows,"total":total,"width":width}),
        ));
    }
    if !data.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]) {
        return Err("不支持的工作簿格式".into());
    }
    let mut book = Xls::new(Cursor::new(data)).map_err(|_| "无法解析旧版工作簿")?;
    let names = book.sheet_names();
    let name = names.get(index).ok_or("找不到工作表")?;
    let range = book.worksheet_range(name).map_err(|_| "读取工作表失败")?;
    for row in range.rows().skip(offset).take(200) {
        let mut cells = vec![];
        for value in row.iter().take(128) {
            let text: String = value.to_string().chars().take(4096).collect();
            budget = budget.checked_sub(text.len()).ok_or("当前页文本量过大")?;
            cells.push(text);
        }
        rows.push(cells);
    }
    Ok(Output::Json(
        json!({"names":names,"rows":rows,"total":range.height(),"width":range.width()}),
    ))
}

pub fn preview(root: &Path, request: Request) -> Result<Output> {
    let root = root.canonicalize().map_err(|_| "工作区不可用")?;
    let relative = archive::safe_name(&request.path)?;
    let path = root
        .join(&relative)
        .canonicalize()
        .map_err(|_| "文件不存在")?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err("文件不在当前工作区".into());
    }
    let mut file = File::open(&path).map_err(|_| "文件不可读")?;
    let size = file.metadata().map_err(|_| "文件信息不可用")?.len();
    let offset = request.offset.unwrap_or_default();
    let length = request.length.unwrap_or(MIB).min(MIB);
    if request.container.is_none() && request.entry.is_none() {
        match request.action {
            Action::Stat => return Ok(Output::Json(json!({"path":request.path,"size":size}))),
            Action::Read => {
                file.seek(SeekFrom::Start(offset))
                    .map_err(|_| "无效的文件偏移量")?;
                return limited(file.take(length), length).map(Output::Bytes);
            }
            Action::Thumbnail => return thumbnail(limited(file, MAX_MEMBER)?),
            Action::Sheet => return sheet(limited(file, 12 * MIB)?, &request),
            _ => {}
        }
    }
    if size > 256 * MIB {
        return Err("压缩包超过 256 MiB".into());
    }
    let mut input = archive::Input::File(file);
    let mut name = relative.as_str();
    if let Some(container) = &request.container {
        if matches!(request.action, Action::Extract) {
            return Err("请先提取外层文件".into());
        }
        let bytes = archive::member(input, name, container, &request)?;
        input = archive::Input::Memory(Cursor::new(bytes));
        name = container;
    }
    match request.action {
        Action::List => archive::list(input, name, &request),
        Action::Extract => archive::extract(input, name, &request, &root),
        _ => {
            let entry = request.entry.as_deref().ok_or("请选择压缩包成员")?;
            let bytes = archive::member(input, name, entry, &request)?;
            match request.action {
                Action::Sheet => sheet(bytes, &request),
                Action::Thumbnail => thumbnail(bytes),
                Action::Stat => Ok(Output::Json(json!({"path":entry,"size":bytes.len()}))),
                _ => Ok(Output::Bytes(bytes)),
            }
        }
    }
}
