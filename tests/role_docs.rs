//! Regression tests for the docs role: PDF, DOCX, XLSX/ODS, Jupyter notebooks.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui_image::picker::Picker;

#[path = "../src/docs/standalone.rs"]
mod docs;

use docs::docx::{DocxBlock, load_docx, sample_docx_bytes};
use docs::inflate::{deflate_stored, inflate_raw};
use docs::limits::MAX_TOOL_OUTPUT_BYTES;
use docs::notebook::{NbCellKind, NbOutput, load_ipynb, sample_ipynb};
use docs::ods::{load_ods, sample_ods_bytes};
use docs::pdf::{
    build_simple_pdf, extract_text_from_content, extract_text_with_tools, load_pdf_bytes,
};
use docs::tools::{
    remove_quietly, run_tool, run_tool_with_timeout, tool_available, write_temp_file,
};
use docs::xlsx::{load_xlsx, sample_xlsx_bytes};
use docs::zip::{ZipArchive, build_deflate_zip, build_store_zip, sanitize_zip_name};
use docs::{DocsKind, kind_from_path, sniff_docs};
use docs::{DocsViewer, commands};
use peek::theme::{Theme, ThemeName};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn picker() -> Picker {
    Picker::halfblocks()
}

fn theme() -> Theme {
    Theme::from_name(ThemeName::Kitty)
}

fn render_text(viewer: &mut DocsViewer) -> String {
    let backend = TestBackend::new(90, 28);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| viewer.render(frame, frame.area(), &theme()))
        .unwrap();
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/role-docs")
}

#[test]
fn detect_paths_and_magic() {
    assert_eq!(
        kind_from_path(std::path::Path::new("a.pdf")),
        Some(DocsKind::Pdf)
    );
    assert_eq!(
        kind_from_path(std::path::Path::new("notes.IPYNB")),
        Some(DocsKind::Ipynb)
    );
    assert_eq!(sniff_docs(b"%PDF-1.7"), Some(DocsKind::Pdf));
    assert_eq!(sniff_docs(sample_ipynb().as_bytes()), Some(DocsKind::Ipynb));
    assert_eq!(sniff_docs(&sample_docx_bytes()), Some(DocsKind::Docx));
    assert_eq!(sniff_docs(&sample_xlsx_bytes()), Some(DocsKind::Xlsx));
    assert_eq!(sniff_docs(&sample_ods_bytes()), Some(DocsKind::Ods));
}

#[test]
fn zip_store_deflate_and_slip() {
    let stored = build_store_zip(&[("word/document.xml", b"<w:t>ok</w:t>")]);
    let archive = ZipArchive::parse(&stored).unwrap();
    assert_eq!(archive.read("word/document.xml").unwrap(), b"<w:t>ok</w:t>");

    let deflated = build_deflate_zip("xl/workbook.xml", b"<workbook/>");
    let archive = ZipArchive::parse(&deflated).unwrap();
    assert_eq!(archive.read("xl/workbook.xml").unwrap(), b"<workbook/>");

    assert!(sanitize_zip_name("../secret").is_err());
    assert!(sanitize_zip_name("/etc/passwd").is_err());
    assert!(sanitize_zip_name("word/../../x").is_err());
}

#[test]
fn inflate_limits_and_roundtrip() {
    let packed = deflate_stored(b"peek-docs");
    assert_eq!(inflate_raw(&packed, 64).unwrap(), b"peek-docs");
    assert!(inflate_raw(&packed, 2).is_err());
}

#[test]
fn pdf_text_pages_search_and_goto() {
    let pdf = build_simple_pdf("Hello Peek PDF");
    let doc = load_pdf_bytes(&pdf).unwrap();
    assert_eq!(doc.pages.len(), 1);
    assert!(doc.pages[0].text.contains("Hello Peek PDF"));
    assert!(extract_text_from_content(b"BT (Alpha) Tj (Beta) Tj ET").contains("Alpha"));

    let mut viewer = DocsViewer::from_bytes("demo.pdf", &pdf, DocsKind::Pdf, picker());
    viewer.goto_line(1);
    assert_eq!(viewer.current_line(), 1);
    viewer.handle_key(key(KeyCode::Char('/')), &theme());
    for ch in "Peek".chars() {
        viewer.handle_key(key(KeyCode::Char(ch)), &theme());
    }
    viewer.handle_key(key(KeyCode::Enter), &theme());
    let text = render_text(&mut viewer);
    assert!(
        text.contains("Hello Peek PDF") || text.contains("PDF"),
        "{text}"
    );
    viewer.shutdown();
}

#[test]
fn docx_text_table_and_render() {
    let doc = load_docx(&sample_docx_bytes()).unwrap();
    assert!(
        doc.blocks
            .iter()
            .any(|b| matches!(b, DocxBlock::Heading { text, .. } if text.contains("Отчёт")))
    );
    assert!(
        doc.blocks
            .iter()
            .any(|b| matches!(b, DocxBlock::Table { rows } if rows.iter().any(|r| r.iter().any(|c| c == "42"))))
    );

    let mut viewer =
        DocsViewer::from_bytes("demo.docx", &sample_docx_bytes(), DocsKind::Docx, picker());
    let text = render_text(&mut viewer);
    assert!(text.contains("Отчёт") || text.contains("alpha"), "{text}");
}

#[test]
fn xlsx_sheets_and_switch() {
    let book = load_xlsx(&sample_xlsx_bytes()).unwrap();
    assert_eq!(book.sheets.len(), 2);
    assert_eq!(book.sheets[0].cell(1, 0), "apple");
    assert_eq!(book.sheets[1].cell(0, 0), "second-sheet");

    let mut viewer =
        DocsViewer::from_bytes("demo.xlsx", &sample_xlsx_bytes(), DocsKind::Xlsx, picker());
    let first = render_text(&mut viewer);
    assert!(
        first.contains("apple") || first.contains("Sales"),
        "{first}"
    );
    viewer.handle_key(key(KeyCode::Tab), &theme());
    let second = render_text(&mut viewer);
    assert!(
        second.contains("second-sheet") || second.contains("Notes"),
        "{second}"
    );
}

#[test]
fn ods_sheets() {
    let book = load_ods(&sample_ods_bytes()).unwrap();
    assert_eq!(book.sheets[0].cell(1, 0), "груша");
    let mut viewer =
        DocsViewer::from_bytes("demo.ods", &sample_ods_bytes(), DocsKind::Ods, picker());
    let text = render_text(&mut viewer);
    assert!(text.contains("груша") || text.contains("Лист1"), "{text}");
}

#[test]
fn notebook_markdown_code_saved_output_not_executed() {
    let nb = load_ipynb(sample_ipynb().as_bytes()).unwrap();
    assert_eq!(nb.cells[0].kind, NbCellKind::Markdown);
    assert!(matches!(&nb.cells[1].outputs[0], NbOutput::Text(t) if t.contains("hello peek")));

    let evil = r#"{
      "nbformat": 4,
      "metadata": {},
      "cells": [{
        "cell_type": "code",
        "execution_count": 1,
        "metadata": {},
        "source": ["raise RuntimeError('must-not-run')\n"],
        "outputs": [{"output_type": "stream", "name": "stdout", "text": ["saved-only\n"]}]
      }]
    }"#;
    let parsed = load_ipynb(evil.as_bytes()).unwrap();
    assert!(parsed.cells[0].source.contains("must-not-run"));
    assert!(matches!(&parsed.cells[0].outputs[0], NbOutput::Text(t) if t.contains("saved-only")));

    let mut viewer = DocsViewer::from_bytes(
        "demo.ipynb",
        sample_ipynb().as_bytes(),
        DocsKind::Ipynb,
        picker(),
    );
    let text = render_text(&mut viewer);
    assert!(
        text.contains("Demo notebook") || text.contains("hello peek"),
        "{text}"
    );
}

#[test]
fn encrypted_pdf_is_rejected_without_crash() {
    let mut pdf = build_simple_pdf("secret");
    pdf.extend_from_slice(b"\ntrailer << /Encrypt 9 0 R >>\n");
    let doc = load_pdf_bytes(&pdf).unwrap();
    assert!(doc.encrypted);
}

#[test]
fn palette_commands_are_exported() {
    let ids: Vec<_> = commands().iter().map(|c| c.id).collect();
    assert!(ids.contains(&"docs.search"));
    assert!(ids.contains(&"docs.sheet.next"));
}

#[test]
fn example_notebook_fixture_loads_if_present() {
    let path = examples_dir().join("demo.ipynb");
    if path.exists() {
        let bytes = std::fs::read(&path).unwrap();
        let nb = load_ipynb(&bytes).unwrap();
        assert!(!nb.cells.is_empty());
    }
}

#[test]
fn example_pdf_fixture_loads_if_present() {
    let path = examples_dir().join("demo.pdf");
    if path.exists() {
        let bytes = std::fs::read(&path).unwrap();
        let doc = load_pdf_bytes(&bytes).unwrap();
        assert!(!doc.pages.is_empty());
    }
}

#[test]
fn run_tool_reads_256kib_stdout_without_pipe_stall() {
    let started = std::time::Instant::now();
    let out = run_tool("head", &["-c", "262144", "/dev/zero"])
        .expect("256 KiB stdout must not stall the helper");
    assert_eq!(out.len(), 262144);
    assert!(out.iter().all(|&b| b == 0));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "256 KiB capture waited too long: {:?}",
        started.elapsed()
    );
}

#[test]
fn run_tool_drains_large_stderr_and_keeps_stdout() {
    assert!(
        tool_available("python3"),
        "python3 is required for helper capture regression"
    );
    let script = "import sys; sys.stderr.buffer.write(b'e'*200000); sys.stdout.write('ok')";
    let started = std::time::Instant::now();
    let out = run_tool("python3", &["-c", script]).expect("helper with large stderr must finish");
    assert_eq!(out, b"ok");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "stderr drain waited too long: {:?}",
        started.elapsed()
    );
}

#[test]
fn run_tool_times_out_hung_helper() {
    let started = std::time::Instant::now();
    let err = run_tool_with_timeout("sleep", &["30"], std::time::Duration::from_millis(250))
        .expect_err("hung helper must time out");
    assert!(
        err.contains("время ожидания") || err.contains("sleep"),
        "{err}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "timeout waited too long: {:?}",
        started.elapsed()
    );
}

#[test]
fn run_tool_rejects_stdout_over_byte_limit() {
    let over = (MAX_TOOL_OUTPUT_BYTES + 1).to_string();
    let started = std::time::Instant::now();
    let err = run_tool("head", &["-c", over.as_str(), "/dev/zero"])
        .expect_err("stdout over limit must fail");
    assert!(
        err.contains("лимит") || err.contains("limit") || err.contains("exceeded"),
        "{err}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "limit rejection waited too long: {:?}",
        started.elapsed()
    );
}

fn build_multiline_pdf(lines: usize, line: &str) -> Vec<u8> {
    let escaped = line
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)");
    let mut stream = String::from("BT /F1 10 Tf 12 14000 Td 12 TL\n");
    for _ in 0..lines {
        stream.push_str(&format!("({escaped}) Tj T*\n"));
    }
    stream.push_str("ET\n");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 16000] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut out = b"%PDF-1.1\n".to_vec();
    let mut offsets = vec![0usize];
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for off in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[test]
fn extract_text_with_tools_reads_pdf_text_larger_than_pipe_buffer() {
    if !tool_available("pdftotext") {
        return;
    }
    let marker = "PeekPdfPipeText";
    let line = format!("{marker}{}", "A".repeat(64));
    let pdf = build_multiline_pdf(1200, &line);
    let path = write_temp_file("pdf-pipe", ".pdf", &pdf).expect("temp pdf");
    let started = std::time::Instant::now();
    let pages = extract_text_with_tools(&path, 1);
    remove_quietly(&path);
    let pages = pages.expect("pdftotext must extract large PDF text");
    let joined = pages.join("\n");
    assert!(
        joined.contains(marker),
        "extracted text missing marker, got {} bytes",
        joined.len()
    );
    assert!(
        joined.len() > 64 * 1024,
        "expected PDF text larger than the pipe buffer, got {} bytes",
        joined.len()
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "PDF text extraction waited too long: {:?}",
        started.elapsed()
    );
}
