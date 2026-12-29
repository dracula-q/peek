//! Guards for untrusted local Markdown: path confinement, sanitizers, temp files, limits.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const MAX_MARKDOWN_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_IMAGE_FILE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_IMAGE_EDGE: u32 = 8192;
pub const MAX_IMAGE_ALLOC: u64 = 64 * 1024 * 1024;
pub const MAX_IMAGES: usize = 128;
pub const MAX_DIAGRAMS: usize = 64;
pub const MAX_EXPORT_BYTES: usize = 32 * 1024 * 1024;
pub const DIAGRAM_TIMEOUT: Duration = Duration::from_secs(8);
pub const EXPORT_TIMEOUT: Duration = Duration::from_secs(20);

const LATEX_COMMANDS: &[&str] = &[
    "frac",
    "dfrac",
    "tfrac",
    "binom",
    "sqrt",
    "sum",
    "prod",
    "int",
    "oint",
    "iint",
    "iiint",
    "lim",
    "liminf",
    "limsup",
    "inf",
    "sup",
    "max",
    "min",
    "log",
    "ln",
    "exp",
    "sin",
    "cos",
    "tan",
    "cot",
    "sec",
    "csc",
    "arcsin",
    "arccos",
    "arctan",
    "sinh",
    "cosh",
    "tanh",
    "det",
    "dim",
    "ker",
    "deg",
    "gcd",
    "hom",
    "arg",
    "Pr",
    "left",
    "right",
    "big",
    "Big",
    "bigg",
    "Bigg",
    "bigl",
    "bigr",
    "Bigl",
    "Bigr",
    "biggl",
    "biggr",
    "Biggl",
    "Biggr",
    "langle",
    "rangle",
    "lfloor",
    "rfloor",
    "lceil",
    "rceil",
    "lvert",
    "rvert",
    "lVert",
    "rVert",
    "vert",
    "Vert",
    "overline",
    "underline",
    "widehat",
    "widetilde",
    "overrightarrow",
    "overleftarrow",
    "hat",
    "tilde",
    "bar",
    "vec",
    "dot",
    "ddot",
    "breve",
    "check",
    "acute",
    "grave",
    "mathring",
    "mathrm",
    "mathbf",
    "mathit",
    "mathsf",
    "mathtt",
    "mathcal",
    "mathbb",
    "mathfrak",
    "boldsymbol",
    "operatorname",
    "text",
    "textrm",
    "textbf",
    "textit",
    "mbox",
    "hbox",
    "displaystyle",
    "textstyle",
    "scriptstyle",
    "scriptscriptstyle",
    "quad",
    "qquad",
    "hspace",
    "vspace",
    "phantom",
    "hphantom",
    "vphantom",
    "smash",
    "overset",
    "underset",
    "stackrel",
    "overbrace",
    "underbrace",
    "pmod",
    "bmod",
    "pod",
    "choose",
    "atop",
    "above",
    "over",
    "brace",
    "brack",
    "begin",
    "end",
    "nonumber",
    "notag",
    "tag",
    "label",
    "infty",
    "partial",
    "nabla",
    "cdot",
    "cdots",
    "ldots",
    "dots",
    "vdots",
    "ddots",
    "times",
    "div",
    "pm",
    "mp",
    "leq",
    "geq",
    "neq",
    "approx",
    "equiv",
    "sim",
    "simeq",
    "cong",
    "propto",
    "subset",
    "supset",
    "subseteq",
    "supseteq",
    "in",
    "notin",
    "ni",
    "cup",
    "cap",
    "setminus",
    "emptyset",
    "varnothing",
    "forall",
    "exists",
    "nexists",
    "neg",
    "land",
    "lor",
    "wedge",
    "vee",
    "oplus",
    "otimes",
    "odot",
    "circ",
    "bullet",
    "star",
    "ast",
    "to",
    "rightarrow",
    "leftarrow",
    "leftrightarrow",
    "Rightarrow",
    "Leftarrow",
    "Leftrightarrow",
    "mapsto",
    "implies",
    "iff",
    "uparrow",
    "downarrow",
    "alpha",
    "beta",
    "gamma",
    "delta",
    "epsilon",
    "varepsilon",
    "zeta",
    "eta",
    "theta",
    "vartheta",
    "iota",
    "kappa",
    "lambda",
    "mu",
    "nu",
    "xi",
    "pi",
    "varpi",
    "rho",
    "varrho",
    "sigma",
    "varsigma",
    "tau",
    "upsilon",
    "phi",
    "varphi",
    "chi",
    "psi",
    "omega",
    "Gamma",
    "Delta",
    "Theta",
    "Lambda",
    "Xi",
    "Pi",
    "Sigma",
    "Upsilon",
    "Phi",
    "Psi",
    "Omega",
    "ell",
    "hbar",
    "Re",
    "Im",
    "aleph",
    "wp",
    "prime",
    "backslash",
    "mid",
    "parallel",
    "perp",
    "angle",
    "triangle",
    "square",
    "diamond",
    "colon",
    "smallsetminus",
    ",",
    ";",
    ":",
    "!",
    " ",
    "{",
    "}",
    "%",
    "$",
    "&",
    "#",
    "_",
    "\\",
    "|",
    "[",
    "]",
];

const LATEX_ENVIRONMENTS: &[&str] = &[
    "equation",
    "equation*",
    "align",
    "align*",
    "aligned",
    "gather",
    "gather*",
    "gathered",
    "split",
    "cases",
    "matrix",
    "pmatrix",
    "bmatrix",
    "vmatrix",
    "Vmatrix",
    "smallmatrix",
    "array",
    "displaymath",
    "math",
    "eqnarray",
    "eqnarray*",
    "multline",
    "multline*",
    "subequations",
];

const SHELL_BINARIES: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "csh", "tcsh", "ksh", "mksh", "env", "busybox", "python",
    "python3", "perl", "ruby", "node", "php", "lua",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathGuardError {
    Remote,
    Rejected(String),
}

pub fn truncate_markdown(input: &str) -> &str {
    if input.len() <= MAX_MARKDOWN_BYTES {
        return input;
    }
    let mut end = MAX_MARKDOWN_BYTES;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

pub fn has_control_chars(s: &str) -> bool {
    s.chars().any(|c| c.is_control())
}

pub fn is_remote_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("data:")
        || lower.starts_with("javascript:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("about:")
}

pub fn percent_decode_strict(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h1 = from_hex(bytes[i + 1]);
            let h2 = from_hex(bytes[i + 2]);
            if let (Some(a), Some(b)) = (h1, h2) {
                out.push((a << 4) | b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    if out.contains(&0) {
        return Err("path contains NUL".to_string());
    }
    String::from_utf8(out).map_err(|_| "path is not valid UTF-8".to_string())
}

fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                let _ = out.pop();
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

fn path_within(root: &Path, candidate: &Path) -> bool {
    candidate == root || candidate.starts_with(root)
}

/// Resolve a document-relative local path and refuse escapes from `base_dir`.
pub fn confine_document_path(
    url: &str,
    base_dir: Option<&Path>,
) -> Result<PathBuf, PathGuardError> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(PathGuardError::Rejected("empty path".to_string()));
    }
    if has_control_chars(trimmed) {
        return Err(PathGuardError::Rejected(
            "path contains control characters".to_string(),
        ));
    }
    if is_remote_url(trimmed) {
        return Err(PathGuardError::Remote);
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("mailto:") {
        return Err(PathGuardError::Rejected(
            "mailto is not a local path".to_string(),
        ));
    }

    let without_scheme = if lower.starts_with("file://") {
        let rest = &trimmed[7..];
        rest.strip_prefix("localhost").unwrap_or(rest)
    } else if trimmed.contains("://") {
        return Err(PathGuardError::Rejected(format!(
            "blocked scheme in {trimmed}"
        )));
    } else {
        trimmed
    };

    let path_part = without_scheme.split('#').next().unwrap_or(without_scheme);
    if path_part.is_empty() {
        return Err(PathGuardError::Rejected("empty path".to_string()));
    }
    let decoded = percent_decode_strict(path_part).map_err(PathGuardError::Rejected)?;
    if decoded.contains('\0') {
        return Err(PathGuardError::Rejected("path contains NUL".to_string()));
    }

    let Some(base) = base_dir else {
        return Err(PathGuardError::Rejected(
            "no document directory; local path refused".to_string(),
        ));
    };

    let raw = Path::new(&decoded);
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        base.join(raw)
    };
    let normalized = normalize_lexically(&joined);
    let root = normalize_lexically(base);
    if !path_within(&root, &normalized) {
        return Err(PathGuardError::Rejected(
            "path escapes document directory".to_string(),
        ));
    }

    if normalized.exists() {
        let canon = fs::canonicalize(&normalized)
            .map_err(|e| PathGuardError::Rejected(format!("canonicalize failed: {e}")))?;
        let root_canon = fs::canonicalize(base).unwrap_or(root);
        if !path_within(&root_canon, &canon) {
            return Err(PathGuardError::Rejected(
                "symlink escapes document directory".to_string(),
            ));
        }
    }
    Ok(normalized)
}

/// Resolve a local Markdown path without confining it to `base_dir`.
/// Call only after an explicit user action. Remote schemes stay rejected.
pub fn resolve_local_path_unconfined(
    url: &str,
    base_dir: Option<&Path>,
) -> Result<PathBuf, PathGuardError> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(PathGuardError::Rejected("empty path".to_string()));
    }
    if has_control_chars(trimmed) {
        return Err(PathGuardError::Rejected(
            "path contains control characters".to_string(),
        ));
    }
    if is_remote_url(trimmed) {
        return Err(PathGuardError::Remote);
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("mailto:") {
        return Err(PathGuardError::Rejected(
            "mailto is not a local path".to_string(),
        ));
    }

    let without_scheme = if lower.starts_with("file://") {
        let rest = &trimmed[7..];
        rest.strip_prefix("localhost").unwrap_or(rest)
    } else if trimmed.contains("://") {
        return Err(PathGuardError::Rejected(format!(
            "blocked scheme in {trimmed}"
        )));
    } else {
        trimmed
    };

    let path_part = without_scheme.split('#').next().unwrap_or(without_scheme);
    if path_part.is_empty() {
        return Err(PathGuardError::Rejected("empty path".to_string()));
    }
    let decoded = percent_decode_strict(path_part).map_err(PathGuardError::Rejected)?;
    if decoded.contains('\0') {
        return Err(PathGuardError::Rejected("path contains NUL".to_string()));
    }

    let raw = Path::new(&decoded);
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else if let Some(base) = base_dir {
        base.join(raw)
    } else {
        return Err(PathGuardError::Rejected(
            "no document directory; local path refused".to_string(),
        ));
    };
    Ok(normalize_lexically(&joined))
}

pub fn path_needs_outside_consent(url: &str, base_dir: Option<&Path>) -> bool {
    matches!(
        confine_document_path(url, base_dir),
        Err(PathGuardError::Rejected(reason))
            if reason.contains("escape") || reason.contains("document directory")
    ) && resolve_local_path_unconfined(url, base_dir).is_ok()
}

pub fn is_safe_href(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || has_control_chars(trimmed) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("about:")
        || lower.starts_with("file:")
        || lower.starts_with("mailto:")
        || lower.starts_with("//")
    {
        return false;
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return true;
    }
    if trimmed.starts_with('#') {
        return true;
    }
    !trimmed.contains("://")
}

pub fn sanitize_latex_for_render(source: &str) -> Result<String, String> {
    if source.len() > 64 * 1024 {
        return Err("diagram source exceeds 64 KiB".to_string());
    }
    if source.contains('\0') || source.contains("^^") {
        return Err("LaTeX: refused unsafe source".to_string());
    }
    let body = source.trim();
    if body.is_empty() {
        return Err("LaTeX: empty source".to_string());
    }
    if body.contains("\\documentclass")
        || body.contains("\\usepackage")
        || body.contains("\\input")
        || body.contains("\\include")
        || body.contains("\\write")
        || body.contains("\\openin")
        || body.contains("\\openout")
        || body.contains("\\read")
        || body.contains("\\catcode")
        || body.contains("\\csname")
        || body.contains("\\special")
        || body.contains("\\directlua")
        || body.contains("\\includegraphics")
    {
        return Err("LaTeX: refused command that can read, write, or execute".to_string());
    }

    let chars: Vec<char> = body.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '%' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if chars[i] != '\\' {
            i += 1;
            continue;
        }
        i += 1;
        if i >= chars.len() {
            return Err("LaTeX: trailing backslash".to_string());
        }
        let cmd = if chars[i].is_ascii_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphabetic() {
                i += 1;
            }
            chars[start..i].iter().collect::<String>()
        } else {
            let c = chars[i];
            i += 1;
            c.to_string()
        };
        if !LATEX_COMMANDS.iter().any(|allowed| *allowed == cmd) {
            return Err(format!("LaTeX: refused command \\{cmd}"));
        }
        if cmd == "begin" || cmd == "end" {
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i >= chars.len() || chars[i] != '{' {
                return Err("LaTeX: environment name missing".to_string());
            }
            i += 1;
            let start = i;
            while i < chars.len() && chars[i] != '}' {
                i += 1;
            }
            if i >= chars.len() {
                return Err("LaTeX: unclosed environment name".to_string());
            }
            let env: String = chars[start..i].iter().collect();
            i += 1;
            if !LATEX_ENVIRONMENTS.iter().any(|allowed| *allowed == env) {
                return Err(format!("LaTeX: refused environment {env}"));
            }
        }
    }
    Ok(body.to_string())
}

pub fn sanitize_mermaid_for_render(source: &str) -> Result<(), String> {
    if source.len() > 64 * 1024 {
        return Err("diagram source exceeds 64 KiB".to_string());
    }
    if source.contains('\0') {
        return Err("Mermaid: refused unsafe source".to_string());
    }
    let lower = source.to_ascii_lowercase();
    if lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("file:")
        || lower.contains("javascript:")
        || lower.contains("data:")
        || source.contains('<')
        || source.contains("%%{")
        || lower.contains("click ")
        || lower.contains("href")
        || lower.contains("callback")
    {
        return Err("Mermaid: refused source that can load content or run actions".to_string());
    }
    Ok(())
}

pub fn is_shell_binary(bin: &str) -> bool {
    let name = Path::new(bin)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(bin)
        .to_ascii_lowercase();
    SHELL_BINARIES.iter().any(|shell| *shell == name)
}

pub fn create_private_temp_dir(prefix: &str) -> Result<PathBuf, String> {
    let base = std::env::temp_dir();
    for attempt in 0..32u32 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = base.join(format!("{prefix}-{}-{nanos}-{attempt}", std::process::id()));
        match fs::create_dir(&dir) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
                        .map_err(|e| format!("temp dir chmod: {e}"))?;
                }
                return Ok(dir);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(format!("temp dir: {err}")),
        }
    }
    Err("temp dir: could not create exclusive directory".to_string())
}

pub fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if path.exists() {
        let meta =
            fs::symlink_metadata(path).map_err(|e| format!("stat {}: {e}", path.display()))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(format!("refusing to overwrite {}", path.display()));
        }
        fs::remove_file(path).map_err(|e| format!("replace {}: {e}", path.display()))?;
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    file.write_all(bytes)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    file.sync_all()
        .map_err(|e| format!("fsync {}: {e}", path.display()))?;
    Ok(())
}

pub fn ensure_regular_output(path: &Path, work_dir: &Path, max_bytes: u64) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("output missing: {e}"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("diagram output is not a regular file".to_string());
    }
    if meta.len() > max_bytes {
        return Err("diagram output exceeds size limit".to_string());
    }
    let canon = fs::canonicalize(path).map_err(|e| format!("output path: {e}"))?;
    let root = fs::canonicalize(work_dir).unwrap_or_else(|_| work_dir.to_path_buf());
    if !path_within(&root, &canon) {
        return Err("diagram output escaped work directory".to_string());
    }
    Ok(())
}

pub fn refuse_symlink_write_target(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err("refusing to write through a symlink".to_string());
            }
            if !meta.is_file() {
                return Err("export target is not a regular file".to_string());
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("stat failed: {err}")),
    }
}

pub fn run_command_timeout(
    cmd: &mut Command,
    label: &str,
    timeout: Duration,
) -> Result<(), String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("{label} spawn failed: {e}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                let mut err = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    use std::io::Read;
                    let _ = stderr.read_to_string(&mut err);
                }
                let snippet: String = err.chars().take(180).collect();
                return Err(format!("{label} failed: {snippet}"));
            }
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{label} timed out"));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(format!("{label} wait failed: {e}")),
        }
    }
}
