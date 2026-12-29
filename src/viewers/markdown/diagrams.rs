use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use image::DynamicImage;
use ratatui::layout::Size;
use ratatui_image::Resize;
use ratatui_image::picker::Picker;
use ratatui_image::sliced::SlicedProtocol;

use super::links::find_bin;
use super::mermaid::render_mermaid_unicode;
use super::parser::{DiagramKind, DiagramRef};
use super::safety::{
    DIAGRAM_TIMEOUT, create_private_temp_dir, ensure_regular_output, run_command_timeout,
    sanitize_latex_for_render, sanitize_mermaid_for_render, write_private_file,
};

pub const MAX_DIAGRAM_SOURCE: usize = 64 * 1024;
pub const MAX_DIAGRAM_PNG: u64 = 8 * 1024 * 1024;
const MAX_INLINE_ROWS: u16 = 16;

#[derive(Debug, Clone)]
pub enum DiagramStatus {
    Idle,
    Ready,
    Failed(String),
}

pub struct DiagramEntry {
    pub status: DiagramStatus,
    pub image: Option<DynamicImage>,
    pub text: Option<Vec<String>>,
    pub pixel_width: u32,
    pub pixel_height: u32,
    cached: Option<(Size, SlicedProtocol)>,
}

pub struct DiagramCache {
    entries: HashMap<usize, DiagramEntry>,
    work_dir: PathBuf,
}

impl DiagramCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            work_dir: PathBuf::new(),
        }
    }

    fn ensure_work_dir(&mut self) -> Result<PathBuf, String> {
        if self.work_dir.as_os_str().is_empty() || !self.work_dir.is_dir() {
            self.work_dir = create_private_temp_dir("peek-md")?;
        }
        Ok(self.work_dir.clone())
    }

    pub fn reset(&mut self) {
        self.entries.clear();
    }

    pub fn status(&self, idx: usize) -> DiagramStatus {
        self.entries
            .get(&idx)
            .map(|e| e.status.clone())
            .unwrap_or(DiagramStatus::Idle)
    }

    pub fn is_ready(&self, idx: usize) -> bool {
        matches!(self.status(idx), DiagramStatus::Ready)
    }

    pub fn failure_reason(&self, idx: usize) -> Option<String> {
        match self.status(idx) {
            DiagramStatus::Failed(reason) => Some(reason),
            _ => None,
        }
    }

    pub fn text_lines(&self, idx: usize) -> Option<&[String]> {
        self.entries.get(&idx).and_then(|e| e.text.as_deref())
    }

    /// Render a diagram only after an explicit user action. Cached after first attempt.
    pub fn ensure(&mut self, idx: usize, diagram: &DiagramRef) {
        if self.entries.contains_key(&idx) {
            return;
        }
        let entry = match render_diagram(self, idx, diagram) {
            Ok(RenderedDiagram::Text(lines)) => DiagramEntry {
                pixel_width: 0,
                pixel_height: 0,
                image: None,
                text: Some(lines),
                status: DiagramStatus::Ready,
                cached: None,
            },
            Ok(RenderedDiagram::Image(image)) => DiagramEntry {
                pixel_width: image.width(),
                pixel_height: image.height(),
                image: Some(image),
                text: None,
                status: DiagramStatus::Ready,
                cached: None,
            },
            Err(reason) => DiagramEntry {
                status: DiagramStatus::Failed(reason),
                image: None,
                text: None,
                pixel_width: 0,
                pixel_height: 0,
                cached: None,
            },
        };
        self.entries.insert(idx, entry);
    }

    pub fn estimate_cell_size(
        &self,
        picker: &Picker,
        idx: usize,
        max_cols: u16,
        max_rows: u16,
    ) -> Option<Size> {
        let entry = self.entries.get(&idx)?;
        if entry.image.is_none() {
            return None;
        }
        let fs = picker.font_size();
        let fw = fs.width.max(1) as f64;
        let fh = fs.height.max(1) as f64;
        let natural_cols = (entry.pixel_width as f64 / fw).ceil().max(4.0);
        let natural_rows = (entry.pixel_height as f64 / fh).ceil().max(2.0);
        let scale_w = (max_cols.max(4) as f64) / natural_cols;
        let scale_h = (max_rows.max(2) as f64) / natural_rows;
        let scale = scale_w.min(scale_h).min(1.0);
        let cols = (natural_cols * scale).round().max(4.0) as u16;
        let rows = (natural_rows * scale).round().max(2.0) as u16;
        Some(Size::new(
            cols.min(max_cols.max(4)),
            rows.min(max_rows.max(2)).min(MAX_INLINE_ROWS),
        ))
    }

    pub fn ensure_protocol(
        &mut self,
        picker: &Picker,
        idx: usize,
        target: Size,
    ) -> Option<&SlicedProtocol> {
        let entry = self.entries.get_mut(&idx)?;
        let image = entry.image.as_ref()?;
        let needs_rebuild = match &entry.cached {
            Some((sz, _)) => *sz != target,
            None => true,
        };
        if needs_rebuild
            && let Ok(proto) =
                SlicedProtocol::new_with_resize(picker, image.clone(), target, Resize::Fit(None))
        {
            entry.cached = Some((target, proto));
        }
        entry.cached.as_ref().map(|(_, p)| p)
    }

    pub fn cleanup(&mut self) {
        self.entries.clear();
        if !self.work_dir.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.work_dir);
            self.work_dir.clear();
        }
    }
}

impl Drop for DiagramCache {
    fn drop(&mut self) {
        if !self.work_dir.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.work_dir);
        }
    }
}

enum RenderedDiagram {
    Text(Vec<String>),
    Image(DynamicImage),
}

fn render_diagram(
    cache: &mut DiagramCache,
    idx: usize,
    diagram: &DiagramRef,
) -> Result<RenderedDiagram, String> {
    if diagram.source.len() > MAX_DIAGRAM_SOURCE {
        return Err("diagram source exceeds 64 KiB".to_string());
    }
    match diagram.kind {
        DiagramKind::Mermaid => render_mermaid(&diagram.source),
        DiagramKind::Latex => {
            let work_dir = cache.ensure_work_dir()?;
            render_latex(idx, &diagram.source, &work_dir).map(RenderedDiagram::Image)
        }
    }
}

fn render_mermaid(source: &str) -> Result<RenderedDiagram, String> {
    sanitize_mermaid_for_render(source)?;
    render_mermaid_unicode(source).map(RenderedDiagram::Text)
}

fn render_latex(idx: usize, source: &str, work_dir: &Path) -> Result<DynamicImage, String> {
    let safe = sanitize_latex_for_render(source)?;
    let engine = find_bin("pdflatex")
        .or_else(|| find_bin("xelatex"))
        .or_else(|| find_bin("lualatex"))
        .or_else(|| find_bin("tectonic"));
    let Some(engine) = engine else {
        return Err("LaTeX: pdflatex/xelatex/lualatex/tectonic not found in PATH".to_string());
    };
    if !work_dir.is_dir() {
        fs::create_dir(work_dir).map_err(|e| format!("temp dir: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(work_dir, fs::Permissions::from_mode(0o700));
        }
    }
    let tex_path = work_dir.join(format!("math-{idx}.tex"));
    let pdf_path = work_dir.join(format!("math-{idx}.pdf"));
    write_private_file(&tex_path, wrap_latex(&safe).as_bytes())?;

    let engine_name = engine
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("pdflatex");
    let mut cmd = Command::new(&engine);
    cmd.current_dir(work_dir)
        .env("openin_any", "p")
        .env("openout_any", "p")
        .env("shell_escape", "f");
    if engine_name == "tectonic" {
        cmd.arg("--offline").arg("-o").arg(work_dir).arg(&tex_path);
    } else {
        cmd.arg("-no-shell-escape")
            .arg("-interaction=nonstopmode")
            .arg("-halt-on-error")
            .arg("-output-directory")
            .arg(work_dir)
            .arg(&tex_path);
    }
    run_command_timeout(&mut cmd, engine_name, DIAGRAM_TIMEOUT)?;
    ensure_regular_output(&pdf_path, work_dir, MAX_DIAGRAM_PNG)?;

    let png_path = work_dir.join(format!("math-{idx}.png"));
    if let Some(pdftoppm) = find_bin("pdftoppm") {
        let prefix = work_dir.join(format!("math-{idx}"));
        let mut cmd = Command::new(pdftoppm);
        cmd.arg("-png")
            .arg("-r")
            .arg("144")
            .arg("-singlefile")
            .arg(&pdf_path)
            .arg(&prefix)
            .current_dir(work_dir);
        run_command_timeout(&mut cmd, "pdftoppm", DIAGRAM_TIMEOUT)?;
    } else if let Some(pdftocairo) = find_bin("pdftocairo") {
        let mut cmd = Command::new(pdftocairo);
        cmd.arg("-png")
            .arg("-r")
            .arg("144")
            .arg("-singlefile")
            .arg(&pdf_path)
            .arg(work_dir.join(format!("math-{idx}")))
            .current_dir(work_dir);
        run_command_timeout(&mut cmd, "pdftocairo", DIAGRAM_TIMEOUT)?;
    } else {
        return Err("LaTeX: pdftoppm or pdftocairo not found in PATH".to_string());
    }
    load_png_limited(&png_path, work_dir)
}

fn wrap_latex(source: &str) -> String {
    let body = source.trim();
    let inner = if body.starts_with("\\[") || body.starts_with("$$") || body.contains("\\begin{") {
        body.to_string()
    } else {
        format!("\\[\n{body}\n\\]")
    };
    format!(
        "\\documentclass{{article}}\n\\usepackage{{amsmath,amssymb}}\n\\pagestyle{{empty}}\n\\begin{{document}}\n{inner}\n\\end{{document}}\n"
    )
}

fn load_png_limited(path: &Path, work_dir: &Path) -> Result<DynamicImage, String> {
    ensure_regular_output(path, work_dir, MAX_DIAGRAM_PNG)?;
    image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())
        .and_then(|r| r.decode().map_err(|e| e.to_string()))
}
