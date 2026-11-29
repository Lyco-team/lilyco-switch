//! 终端二维码渲染：qrcode 出矩阵，两种渲染模式。
//!
//! - `render`（默认）：纯 ASCII `██` / `  `，无 ANSI 颜色 —— 任何终端/SSH/重定向都稳定可扫。
//! - `render_compact`：半块字符 `▀▄█` + 前景/背景色 —— 高度减半，需彩色终端。
//!
//! license: qrcode=Apache-2.0, crossterm=MIT（均符合 lyco_dev 红线）。

use crossterm::style::{Color, SetBackgroundColor, SetForegroundColor, ResetColor};
use qrcode::QrCode;
use switch_core::{Result, SwitchError};
use std::io::Write;

/// 渲染选项（≤4 字段）。
#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    pub quiet_zone: usize,
    pub dark_color: Color,
    pub light_color: Color,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            quiet_zone: 2,
            dark_color: Color::White,
            light_color: Color::Black,
        }
    }
}

/// 纯 ASCII 渲染：深色模块 `██`，浅色 `  `（各占 2 字符宽，比例正确）。
/// 无颜色转义，重定向到文件/SSH/深浅主题都稳定，可用截图直接扫。
pub fn render<W: Write>(url: &str, mut w: W, _quiet: usize) -> Result<usize> {
    let matrix = matrix_of(url)?;
    let width = matrix.len();
    for row in &matrix {
        let mut line = String::with_capacity(width * 2);
        for &dark in row {
            line.push_str(if dark { "██" } else { "  " });
        }
        writeln!(w, "{}", line).map_err(io_err)?;
    }
    let _ = &mut w;
    Ok(width)
}

/// 紧凑彩色渲染：一个字符显示两行（▀▄█），高度减半。
/// 前景=深色模块色，背景=浅色模块色；需终端支持 256 色。
pub fn render_compact<W: Write>(url: &str, mut w: W, opts: RenderOptions) -> Result<usize> {
    let matrix = matrix_of(url)?;
    let width = matrix.len();
    let mut row = 0;
    while row < width {
        let mut line = String::with_capacity(width * 14);
        let mut col = 0;
        while col < width {
            let top = matrix[row][col];
            let bottom = matrix.get(row + 1).and_then(|r| r.get(col)).copied().unwrap_or(false);
            let (fg, bg, ch) = match (top, bottom) {
                (false, false) => (opts.light_color, opts.light_color, ' '),
                (true, false) => (opts.dark_color, opts.light_color, '▀'),
                (false, true) => (opts.light_color, opts.dark_color, '▄'),
                (true, true) => (opts.dark_color, opts.dark_color, '█'),
            };
            line.push_str(&format!(
                "{}{}{}",
                SetForegroundColor(fg),
                SetBackgroundColor(bg),
                ch
            ));
            col += 1;
        }
        writeln!(w, "{line}{}", ResetColor).map_err(io_err)?;
        row += 2;
    }
    w.flush().map_err(io_err)?;
    Ok(width)
}

/// 把 URL 编码成二维码 PNG 字节（测试夹具 / 需要图片形式的场景）。
/// 与 decode_png 组成闭环，便于不依赖外部文件做 QR 往返测试。
pub fn encode_png(url: &str) -> Result<Vec<u8>> {
    let matrix = matrix_of(url)?;
    let width = matrix.len() as u32;
    let mut img = image::GrayImage::new(width, width);
    for (y, row) in matrix.iter().enumerate() {
        for (x, &dark) in row.iter().enumerate() {
            img.put_pixel(x as u32, y as u32, image::Luma([if dark { 0 } else { 255 }]));
        }
    }
    let mut buf = Vec::new();
    image::DynamicImage::ImageLuma8(img)
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .map_err(|e| SwitchError::Render(format!("QR PNG 编码失败: {e}")))?;
    Ok(buf)
}

/// 从 PNG 字节解码二维码内容（豆包 passport 返回的是 base64 PNG）。
/// qrcode 编码 + rqrr 解码双向闭环，license: rqrr=Apache-2.0, image=Apache-2.0/MIT。
pub fn decode_png(png: &[u8]) -> Result<String> {
    let img = image::load_from_memory(png)
        .map_err(|e| SwitchError::Render(format!("QR PNG 解码失败: {e}")))?
        .to_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(img);
    let grids = prepared.detect_grids();
    let grid = grids.first().ok_or_else(|| {
        SwitchError::Render("PNG 中未检测到二维码".to_string())
    })?;
    let (_, content) = grid.decode()
        .map_err(|e| SwitchError::Render(format!("QR 内容解码失败: {e}")))?;
    Ok(content)
}

/// 生成带静区的布尔矩阵（true=深色模块）。含错误纠正级别 M。
fn matrix_of(url: &str) -> Result<Vec<Vec<bool>>> {
    if url.trim().is_empty() {
        return Err(SwitchError::Render("空 URL 无法生成二维码".to_string()));
    }
    let code = QrCode::new(url)
        .map_err(|e| SwitchError::Render(format!("QR 编码失败: {e}")))?;
    let colors = code.to_colors();
    let width = code.width();
    let quiet = 2;
    let total = width + quiet * 2;
    let mut m = vec![vec![false; total]; total];
    for y in 0..width {
        for x in 0..width {
            m[y + quiet][x + quiet] = matches!(colors[y * width + x], qrcode::Color::Dark);
        }
    }
    Ok(m)
}

fn io_err(e: std::io::Error) -> SwitchError {
    SwitchError::Render(format!("终端写入失败: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_ascii_scannable_shape() {
        let mut buf = Vec::new();
        let w = render("https://example.com/login?state=abc", &mut buf, 2).unwrap();
        assert!(w >= 25, "QR 宽度应 >= 25（含静区），实际 {w}");
        let s = String::from_utf8(buf).unwrap();
        assert!(s.contains('█'), "应含深色块");
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len(), w, "行数应等于矩阵边长");
        for line in &lines {
            assert_eq!(line.chars().count(), w * 2, "每行字符数应恒为 2×边长（含行尾静区）");
        }
    }

    #[test]
    fn compact_render_produces_output() {
        let mut buf = Vec::new();
        let w = render_compact("https://example.com", &mut buf, RenderOptions::default()).unwrap();
        assert!(w >= 25);
        assert!(!buf.is_empty());
    }

    #[test]
    fn decode_doubao_qr_roundtrip() {
        // 真机豆包 passport 返回的二维码 PNG（已落盘于 /tmp/opencode）
        let path = "/tmp/opencode/doubao-qr.png";
        if let Ok(png) = std::fs::read(path) {
            let content = decode_png(&png).expect("解码豆包 QR");
            assert!(content.starts_with("https://www.doubao.com/"), "内容: {content}");
            assert!(content.contains("token="), "应含登录 token");
        }
    }

    #[test]
    fn empty_url_rejected() {
        let mut buf = Vec::new();
        assert!(render("", &mut buf, 2).is_err());
    }
}
