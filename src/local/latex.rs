use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::error::{anyhow, Result};
use crate::local::shell_env::find;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Pdf,
    Xe,
    Lua,
}

impl Program {
    pub(crate) fn binary(self) -> &'static str {
        match self {
            Program::Pdf => "pdflatex",
            Program::Xe => "xelatex",
            Program::Lua => "lualatex",
        }
    }

    fn latexmk_flag(self) -> &'static str {
        match self {
            Program::Pdf => "-pdf",
            Program::Xe => "-xelatex",
            Program::Lua => "-lualatex",
        }
    }

    fn served_by_tectonic(self) -> bool {
        matches!(self, Program::Xe)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Driver {
    Latexmk,
    Direct,
    Tectonic,
}

const PROGRAM_COMMENT_LINES: usize = 16;

pub fn program_from_source(text: &str) -> Option<Program> {
    text.lines()
        .take(PROGRAM_COMMENT_LINES)
        .find_map(program_from_line)
}

fn program_from_line(line: &str) -> Option<Program> {
    let rest = line
        .trim_start_matches('\u{feff}')
        .trim_start()
        .strip_prefix('%')?;
    let rest = rest.trim_start_matches('%').trim_start();
    let rest = rest.strip_prefix('!')?.trim_start().to_ascii_lowercase();
    let rest = rest
        .strip_prefix("tex")
        .or_else(|| rest.strip_prefix("latex"))?
        .trim_start();
    let rest = rest.strip_prefix("ts-").unwrap_or(rest);
    let value = rest
        .strip_prefix("program")?
        .trim_start()
        .strip_prefix('=')?;
    match value.trim() {
        "pdflatex" | "pdflatexmk" => Some(Program::Pdf),
        "xelatex" | "xelatexmk" => Some(Program::Xe),
        "lualatex" | "lualatexmk" => Some(Program::Lua),
        _ => None,
    }
}

const PASS_TIMEOUT: Duration = Duration::from_secs(120);

const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

const LOG_TAIL_BYTES: usize = 8 * 1024;

pub struct Compilation {
    pub engine: String,
    pub note: Option<String>,
    pub pdf: Option<PathBuf>,
    pub had_errors: bool,
    pub log: String,
}

fn on_path(binary: &str) -> bool {
    find(binary).is_some()
}

fn choose_driver(program: Program, available: &dyn Fn(&str) -> bool) -> Option<Driver> {
    if available("latexmk") && available(program.binary()) {
        return Some(Driver::Latexmk);
    }
    if available(program.binary()) {
        return Some(Driver::Direct);
    }
    if available("tectonic") {
        return Some(Driver::Tectonic);
    }
    None
}

pub fn missing_toolchain(source: &Path) -> Option<String> {
    let program = read_head(source)
        .and_then(|head| program_from_source(&head))
        .unwrap_or(Program::Pdf);
    choose_driver(program, &|binary| on_path(binary))
        .is_none()
        .then(install_hint)
}

fn read_head(source: &Path) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(source).ok()?;
    let mut buf = Vec::new();
    file.take(4096).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

pub fn find_engine() -> Option<&'static str> {
    ["latexmk", "tectonic", "pdflatex", "xelatex", "lualatex"]
        .into_iter()
        .find(|binary| on_path(binary))
}

pub fn install_hint() -> String {
    let distribution = if cfg!(target_os = "macos") {
        "MacTeX"
    } else {
        "TeX Live"
    };
    format!(
        "No LaTeX toolchain found on PATH. Install Tectonic — one self-contained \
         binary that fetches each document's packages, though it runs only XeTeX. \
         For every engine and package, install {distribution} instead, which is \
         what Overleaf runs."
    )
}

pub fn install_command() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("brew install tectonic")
    } else {
        None
    }
}

/// Arguments for one pass, given an aux/output directory and the source file
/// name. The name is passed as `./name` so a file called `-foo.tex` or
/// `\input{..}.tex` reaches the engine as a path, not as options or as TeX to
/// execute.
fn pass_args(driver: Driver, program: Program, outdir: &Path, name: &str) -> Vec<String> {
    let outdir = outdir.to_string_lossy().to_string();
    let source = format!("./{name}");
    match driver {
        // -norc keeps latexmk from executing a .latexmkrc the agent wrote.
        // No -halt-on-error: it would make errors LaTeX recovers from fatal.
        Driver::Latexmk => vec![
            "-norc".into(),
            program.latexmk_flag().into(),
            "-interaction=nonstopmode".into(),
            "-no-shell-escape".into(),
            format!("-output-directory={outdir}"),
            source,
        ],
        Driver::Direct => vec![
            "-interaction=nonstopmode".into(),
            "-no-shell-escape".into(),
            format!("-output-directory={outdir}"),
            source,
        ],
        Driver::Tectonic => vec![
            "--outdir".into(),
            outdir,
            "--keep-logs".into(),
            "-Z".into(),
            "continue-on-errors".into(),
            source,
        ],
    }
}

fn driver_binary(driver: Driver, program: Program) -> &'static str {
    match driver {
        Driver::Latexmk => "latexmk",
        Driver::Direct => program.binary(),
        Driver::Tectonic => "tectonic",
    }
}

const BIBLIOGRAPHY_PASSES: usize = 3;

fn pass_count(driver: Driver) -> usize {
    match driver {
        Driver::Direct => 2,
        _ => 1,
    }
}

fn bibliography_tool(outdir: &Path, stem: &str) -> Option<&'static str> {
    if outdir.join(format!("{stem}.bcf")).is_file() {
        return Some("biber");
    }
    let aux = std::fs::read_to_string(outdir.join(format!("{stem}.aux"))).ok()?;
    aux.contains("\\bibdata").then_some("bibtex")
}

fn run_bibliography(
    tool: &'static str,
    outdir: &Path,
    source_dir: &Path,
    stem: &str,
) -> Result<Run> {
    // cwd is the aux dir (bibtex refuses to write outside it), so `.` no longer
    // means the paper's directory — both search paths have to say so.
    let search = format!(
        "{}{}",
        source_dir.to_string_lossy(),
        crate::local::shell_env::PATH_LIST_SEPARATOR
    );
    let mut command = crate::process::command(tool);
    command
        .arg(stem)
        .current_dir(outdir)
        .env("BIBINPUTS", &search)
        .env("BSTINPUTS", &search);
    run_command(command, tool)
}

/// TeX marks every error with a line starting `!`. That, not the exit status,
/// is the signal: `continue-on-errors` makes tectonic exit 0 on a document it
/// only partly typeset, and a paper missing a command it never mentions is
/// exactly the silent lie this feature must not tell.
fn reports_errors(log: &str) -> bool {
    log.lines().any(|line| line.starts_with("! "))
}

fn tail(text: &str) -> String {
    if text.len() <= LOG_TAIL_BYTES {
        return text.to_string();
    }
    let start = text.len() - LOG_TAIL_BYTES;
    let start = (start..text.len())
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(text.len());
    format!("…\n{}", &text[start..])
}

/// SIGKILL the child's whole process group. `latexmk` runs the engine as a
/// grandchild that inherits the pipes, so killing only the direct child would
/// leave it spinning and hold the output readers open forever.
fn kill_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Ok(group) = i32::try_from(child.id()) {
        // SAFETY: spawn put the child in its own group, whose id is its pid.
        unsafe {
            libc::kill(-group, libc::SIGKILL);
        }
    }
    let _ = child.kill();
}

struct Run {
    ok: bool,
    timed_out: bool,
    log: String,
}

fn run_pass(binary: &str, dir: &Path, args: &[String]) -> Result<Run> {
    let mut command = crate::process::command(binary);
    command.args(args).current_dir(dir);
    run_command(command, binary)
}

fn run_command(command: Command, label: &str) -> Result<Run> {
    run_with_timeout(command, label, PASS_TIMEOUT)
}

fn run_with_timeout(mut command: Command, label: &str, timeout: Duration) -> Result<Run> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|e| anyhow!("could not run {label}: {e}"))?;

    let (tx, rx) = mpsc::channel();
    for (stream, is_stdout) in [
        (child.stdout.take().map(Stream::Out), true),
        (child.stderr.take().map(Stream::Err), false),
    ] {
        let Some(stream) = stream else { continue };
        let tx = tx.clone();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = Vec::new();
            let read = match stream {
                Stream::Out(mut s) => s.read_to_end(&mut buf),
                Stream::Err(mut s) => s.read_to_end(&mut buf),
            };
            let _ = tx.send((is_stdout, read.map(|_| buf).unwrap_or_default()));
        });
    }
    drop(tx);

    let deadline = Instant::now() + timeout;
    let (status, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (status, false),
            Ok(None) => {}
            Err(e) => {
                kill_process_tree(&mut child);
                let _ = child.wait();
                return Err(anyhow!("could not wait for {label}: {e}"));
            }
        }
        if Instant::now() >= deadline {
            kill_process_tree(&mut child);
            break (child.wait()?, true);
        }
        std::thread::sleep(Duration::from_millis(50));
    };

    let mut out = Vec::new();
    let mut err = Vec::new();
    let drain_by = Instant::now() + DRAIN_TIMEOUT;
    while let Ok((is_stdout, buf)) =
        rx.recv_timeout(drain_by.saturating_duration_since(Instant::now()))
    {
        if is_stdout {
            out = buf;
        } else {
            err = buf;
        }
    }

    let mut log = String::from_utf8_lossy(&out).into_owned();
    log.push_str(&String::from_utf8_lossy(&err));
    if timed_out {
        log.push_str(&format!(
            "\n{label} timed out after {} seconds and was stopped.\n",
            timeout.as_secs()
        ));
    }
    Ok(Run {
        ok: status.success() && !timed_out,
        timed_out,
        log,
    })
}

enum Stream {
    Out(std::process::ChildStdout),
    Err(std::process::ChildStderr),
}

fn unique_suffix() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}-{n}", std::process::id())
}

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(stem: &str) -> Result<Self> {
        let unique = unique_suffix();
        let dir = std::env::temp_dir().join(format!(
            "orx-latex-{}-{unique}",
            crate::local::slugify(stem)
        ));
        std::fs::create_dir(&dir)
            .map_err(|e| anyhow!("could not create a scratch directory: {e}"))?;
        Ok(Self(dir))
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn compile(source: &Path) -> Result<Compilation> {
    let dir = source
        .parent()
        .ok_or_else(|| anyhow!("file has no parent directory"))?;
    let name = source
        .file_name()
        .ok_or_else(|| anyhow!("file has no name"))?
        .to_string_lossy()
        .into_owned();
    let stem = source
        .file_stem()
        .ok_or_else(|| anyhow!("file has no name"))?
        .to_string_lossy()
        .into_owned();

    let requested = read_head(source).and_then(|head| program_from_source(&head));
    let program = requested.unwrap_or(Program::Pdf);
    let driver =
        choose_driver(program, &|binary| on_path(binary)).ok_or_else(|| anyhow!(install_hint()))?;
    let binary = driver_binary(driver, program);
    let engine = match driver {
        Driver::Latexmk => format!("latexmk ({})", program.binary()),
        _ => binary.to_string(),
    };
    let unhonoured = requested.is_some_and(|p| !p.served_by_tectonic());
    let note = (driver == Driver::Tectonic && unhonoured).then(|| {
        format!(
            "This document asks for {}, but only Tectonic is installed and it runs XeTeX. \
             Install a full TeX distribution to compile it as written.",
            program.binary()
        )
    });

    let scratch = ScratchDir::new(&stem)?;
    mirror_input_directories(source, &scratch.0);
    let args = pass_args(driver, program, &scratch.0, &name);

    let mut log = String::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut clean = true;
    let mut passes = pass_count(driver);
    let mut pass = 0;
    while pass < passes {
        let run = run_pass(binary, dir, &args)?;
        log.push_str(&run.log);
        clean &= run.ok;
        if run.timed_out {
            break;
        }
        if pass == 0 && driver == Driver::Direct {
            if let Some(tool) = bibliography_tool(&scratch.0, &stem) {
                match run_bibliography(tool, &scratch.0, dir, &stem) {
                    Ok(run) => {
                        log.push_str(&run.log);
                        if !run.ok {
                            clean = false;
                            warnings.push(format!("{tool} failed — citations will not resolve."));
                        }
                    }
                    Err(e) => {
                        clean = false;
                        warnings.push(format!("{e} — citations will not resolve."));
                    }
                }
                passes = BIBLIOGRAPHY_PASSES;
            }
        }
        pass += 1;
    }

    if let Ok(bytes) = std::fs::read(scratch.0.join(format!("{stem}.log"))) {
        log.push('\n');
        log.push_str(&String::from_utf8_lossy(&bytes));
    }
    for warning in &warnings {
        log.push('\n');
        log.push_str(warning);
        log.push('\n');
    }
    let had_errors = !clean || reports_errors(&log);

    let produced = scratch.0.join(format!("{stem}.pdf"));
    if !produced.is_file() {
        return Ok(Compilation {
            engine,
            note,
            pdf: None,
            had_errors: true,
            log: tail(&log),
        });
    }

    let destination = write_pdf_beside(source, &produced)?;
    Ok(Compilation {
        engine,
        note,
        pdf: Some(destination),
        had_errors,
        log: tail(&log),
    })
}

fn mirror_input_directories(source: &Path, outdir: &Path) {
    let Ok(text) = std::fs::read_to_string(source) else {
        return;
    };
    for command in ["\\include{", "\\input{"] {
        for piece in text.split(command).skip(1) {
            let Some((arg, _)) = piece.split_once('}') else {
                continue;
            };
            let Some((dir, _)) = arg.trim().rsplit_once('/') else {
                continue;
            };
            let nested = outdir.join(dir);
            if nested.starts_with(outdir) && !dir.contains("..") {
                let _ = std::fs::create_dir_all(&nested);
            }
        }
    }
}

fn write_pdf_beside(source: &Path, produced: &Path) -> Result<PathBuf> {
    let destination = source.with_extension("pdf");
    // `fs::copy` follows a symlink at the destination, so a repo carrying
    // `paper.pdf -> ~/.zshrc` would have that file overwritten. The source is
    // confined to the checkout; a symlink is the one way out of it.
    if destination
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        return Err(anyhow!(
            "{} is a symlink — refusing to overwrite it",
            destination.display()
        ));
    }
    // Unique per write: two compiles of the same file overlap easily (a save
    // recompile landing on an open tab's, or two tabs on one paper). With a
    // fixed staging name the first rename moves the file out from under the
    // second, which then fails ENOENT having already "compiled".
    let staged = destination.with_extension(format!("pdf.{}.orx-tmp", unique_suffix()));
    std::fs::copy(produced, &staged)
        .map_err(|e| anyhow!("compiled, but could not write {}: {e}", staged.display()))?;
    if let Err(e) = std::fs::rename(&staged, &destination) {
        let _ = std::fs::remove_file(&staged);
        return Err(anyhow!(
            "compiled, but could not write {}: {e}",
            destination.display()
        ));
    }
    Ok(destination)
}
