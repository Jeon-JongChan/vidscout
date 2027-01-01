//! Local readiness checks. No user media or network requests. Model loading is explicit.

use std::{fs, io::Read, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};
use serde_json::{json, Value};
use crate::{
    config::{normalize_path, RuntimeConfig, ToolKind},
    prep::{serialize_outcome, CommandOutcome},
    process::{redact_secrets, sanitized_stderr, CommandExecutor, CommandOutput, ExecOptions},
    types::{ResponseStatus, StageError, SCHEMA_VERSION},
};

fn error(code: &str, msg: impl Into<String>) -> StageError {
    StageError::new("doctor", code, msg)
}

fn probe(exec: &dyn CommandExecutor, path: &Path, args: &[&str], opts: &ExecOptions)
    -> Result<CommandOutput, StageError>
{
    let output = exec.run(path, &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(), opts)
        .map_err(|e| error(e.code(), e.message()))?;
    if output.exit_code != 0 {
        let msg = sanitized_stderr(&output.stderr);
        // Avoid returning large FFmpeg configuration banners from a readiness check.
        let bounded: String = msg.chars().rev().take(1400).collect::<String>().chars().rev().collect();
        return Err(error("DOCTOR_PROBE_FAILED", format!("{}: exit {}: {}", path.display(), output.exit_code, bounded)));
    }
    Ok(output)
}

fn version_text(output: &CommandOutput) -> String {
    let source = if output.stdout.is_empty() { &output.stderr } else { &output.stdout };
    redact_secrets(&String::from_utf8_lossy(source)).lines().next().unwrap_or("").chars().take(240).collect()
}

struct Health {
    checks: Vec<Value>,
    errors: Vec<StageError>,
    passed: usize,
}

impl Health {
    fn record(&mut self, name: &str, path: Option<&Path>, result: Result<String, StageError>) {
        let path = path.map(normalize_path);
        match result {
            Ok(detail) => {
                self.passed += 1;
                self.checks.push(json!({"name":name,"status":"ok","path":path,"detail":detail}));
            }
            Err(err) => {
                self.checks.push(json!({"name":name,"status":"error","path":path,"detail":err.message,"code":err.code}));
                self.errors.push(err);
            }
        }
    }
}

pub fn run_doctor(cfg: &RuntimeConfig, exec: &dyn CommandExecutor, load_model: bool,
    elapsed: impl Fn() -> u128) -> CommandOutcome
{
    let mut report = Health { checks: Vec::new(), errors: Vec::new(), passed: 0 };
    // Config is an independent error, not a successful dependency when every tool is absent.
    if let Err(err) = cfg.validate() {
        report.record("configuration", None, Err(err));
    }
    let opts = ExecOptions::new(cfg.timeout);
    for (tool, args) in [
        (ToolKind::YtDlp, &["--ignore-config", "--version"][..]),
        (ToolKind::Whisper, &["--version"][..]),
    ] {
        match cfg.resolve_tool(tool, "doctor") {
            Ok(path) => {
                let result = probe(exec, &path, args, &opts).and_then(|output| {
                    let version = version_text(&output);
                    if version.is_empty() { Err(error("DOCTOR_EMPTY_VERSION", "The executable produced no version information.")) }
                    else { Ok(version) }
                });
                report.record(tool.label(), Some(&path), result);
            }
            Err(err) => report.record(tool.label(), None, Err(err)),
        }
    }

    match cfg.resolve_tool(ToolKind::Ffmpeg, "doctor") {
        Err(err) => report.record("ffmpeg", None, Err(err)),
        Ok(path) => {
            let result = probe(exec, &path, &["-hide_banner", "-version"], &opts).and_then(|output| {
                let version = version_text(&output);
                if version.is_empty() {Err(error("DOCTOR_EMPTY_VERSION", "FFmpeg returned no version."))}
                else {Ok(version)}
            });
            report.record("ffmpeg", Some(&path), result);
            let range = probe(exec, &path, &["-hide_banner", "-h", "protocol=http"], &opts)
                .and_then(|output| {
                    let all = String::from_utf8_lossy(&output.stdout);
                    let err = String::from_utf8_lossy(&output.stderr);
                    if all.lines().chain(err.lines()).any(|l| l.split_whitespace().next() == Some("-request_size")) {
                        Ok("HTTP request_size is available (local help introspection).".into())
                    } else {
                        Err(error("FFMPEG_REQUEST_SIZE_MISSING", "FFmpeg HTTP protocol lacks request_size. Use the supported build."))
                    }
                });
            report.record("ffmpeg-http-range", Some(&path), range);
            // Exercise scale, pad, drawtext with FFmpeg's actual default font, and tile.
            // No media file or remote URL is opened; mux output goes to null.
            let filter = "scale=64:36:force_original_aspect_ratio=decrease,pad=64:36:(ow-iw)/2:(oh-ih)/2:black,drawtext=text='00\\:00':x=6:y=6:fontsize=14:fontcolor=white:box=1:boxcolor=black@0.65:boxborderw=3,tile=1x1";
            let draw = probe(exec, &path, &["-hide_banner","-nostdin","-loglevel","error",
                "-f","lavfi","-i","color=c=black:s=64x36:d=1:r=1",
                "-vf",filter,"-frames:v","1","-f","null","-"], &opts)
                .map(|_| "Local synthetic frame passed scale, pad, drawtext/default font and tile.".into());
            report.record("ffmpeg-visual-filters", Some(&path), draw);
        }
    }

    // Use the same command name as the HTTPS runtime. This probes only the version.
    let curl = Path::new("curl.exe");
    let curl_result = probe(exec, curl, &["-q","--version"], &opts).and_then(|output| {
        let version = version_text(&output);
        if version.is_empty() { Err(error("DOCTOR_EMPTY_VERSION", "curl.exe returned no version.")) }
        else { Ok(format!("{version} (resolved by OS from command name curl.exe)")) }
    });
    report.record("curl.exe", Some(curl), curl_result);

    let model = cfg.resolve_tool(ToolKind::WhisperModel, "doctor");
    match &model {
        Ok(path) => report.record("whisper-model", Some(path), inspect_model(path)),
        Err(err) => report.record("whisper-model", None, Err(err.clone())),
    }
    if load_model {
        let result = match (&model, cfg.resolve_tool(ToolKind::Whisper, "doctor")) {
            (Ok(model_path), Ok(whisper)) => {
                inspect_model(model_path).and_then(|_| load_probe(exec, &whisper, model_path, cfg))
            }
            (Err(err), _) => Err(err.clone()),
            (_, Err(err)) => Err(err),
        };
        report.record("whisper-model-load", model.as_ref().ok().map(PathBuf::as_path), result);
    }
    let status = if report.errors.is_empty() { ResponseStatus::Ok }
        else if report.passed > 0 { ResponseStatus::Partial } else { ResponseStatus::Error };
    let reply = json!({
        "schema_version": SCHEMA_VERSION, "command":"doctor", "status":status,
        "elapsed_ms":elapsed(), "checks":report.checks, "errors":report.errors,
        "model_load_requested":load_model,
        "settings":{"timeout_ms":cfg.timeout.as_millis(),"stt_timeout_ms":cfg.stt_timeout.as_millis(),
            "max_transfer_bytes":cfg.max_transfer_bytes},
        "network_requests":false,
        "network_requests_scope":"vidscout_only",
        "run_directory_created":false,
        "external_tool_side_effects_possible":true,
        "temp_cleanup":"best_effort",
        "limitations":["VidScout performs local checks only; external tools can have their own side effects. This is not a live YouTube/network availability check.",
          "A model header probe is not a hash/integrity check. Without --load-model, actual model loading is untested."]
    });
    serialize_outcome(&reply, status.exit_code())
}

fn inspect_model(path: &Path) -> Result<String, StageError> {
    let mut model = fs::File::open(path).map_err(|e| error("MODEL_READ_FAILED", e.to_string()))?;
    let size = model.metadata().map_err(|e| error("MODEL_READ_FAILED", e.to_string()))?.len();
    let mut prefix = [0u8; 48];
    model.read_exact(&mut prefix).map_err(|e| error("MODEL_INVALID_HEADER", e.to_string()))?;
    // GGML magic 0x67676d6c in little endian. This is the format of the bundled whisper model.
    if prefix[0..4] != *b"lmgg" || size < 1024 * 1024 {
        return Err(error("MODEL_INVALID_HEADER", "Expected a readable Whisper GGML model with plausible file size."));
    }
    Ok(format!("Readable GGML header, {size} bytes; full integrity and model load not checked here."))
}

struct TempProbe(PathBuf);
impl Drop for TempProbe {
    fn drop(&mut self) {
        // Remove only the two self-generated paths, then the uniquely created directory.
        let _ = fs::remove_file(self.0.join("input.wav"));
        let _ = fs::remove_file(self.0.join("out.txt"));
        let _ = fs::remove_dir(&self.0);
    }
}
fn new_probe_dir() -> Result<TempProbe, StageError> {
    let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let base = std::env::temp_dir();
    for n in 0..100 {
        let path = base.join(format!("vidscout-doctor-{}-{time}-{n}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(TempProbe(path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(error("DOCTOR_TEMP_FAILED", e.to_string())),
        }
    }
    Err(error("DOCTOR_TEMP_FAILED", "Cannot create unique local probe directory."))
}

fn load_probe(exec: &dyn CommandExecutor, whisper: &Path, model: &Path, cfg: &RuntimeConfig)
    -> Result<String, StageError>
{
    let tmp = new_probe_dir()?;
    // A short, synthetic two-second silence: PCM signed 16bit, 16kHz, mono.
    // No user data, media or download. Silence need not yield any transcribed words.
    let bytes = 64_000u32;
    let mut wav = Vec::with_capacity(44 + bytes as usize);
    wav.extend_from_slice(b"RIFF"); wav.extend_from_slice(&(36+bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt "); wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&16_000u32.to_le_bytes()); wav.extend_from_slice(&32_000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes()); wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data"); wav.extend_from_slice(&bytes.to_le_bytes());
    wav.resize(44 + bytes as usize, 0);
    let audio = tmp.0.join("input.wav");
    let prefix = tmp.0.join("out");
    fs::write(&audio, wav).map_err(|e| error("DOCTOR_TEMP_FAILED", e.to_string()))?;

    let whisper = fs::canonicalize(whisper).unwrap_or_else(|_| whisper.to_path_buf());
    let model = fs::canonicalize(model).unwrap_or_else(|_| model.to_path_buf());
    let mut opts = ExecOptions::new(cfg.stt_timeout);
    opts.cwd = model.parent().map(Path::to_path_buf);
    let model_name = model.file_name().unwrap_or(model.as_os_str()).to_string_lossy();
    let audio = audio.to_string_lossy();
    let prefix = prefix.to_string_lossy();
    probe(exec, &whisper, &["-m", &model_name, "-f", &audio, "-l", "en", "-t", "1",
        "-ng", "-otxt", "-of", &prefix], &opts)?;
    if !tmp.0.join("out.txt").is_file() {
        return Err(error("MODEL_LOAD_UNCONFIRMED", "Whisper exited successfully but the probe output file was not created."));
    }
    Ok("Whisper loaded the model and produced a text output file from a synthetic silent PCM WAV; speech accuracy not tested.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_model_header_is_rejected() {
        let tmp = new_probe_dir().unwrap();
        let path = tmp.0.join("input.wav");
        fs::write(&path, vec![0u8; 1024*1024]).unwrap();
        assert_eq!(inspect_model(&path).unwrap_err().code, "MODEL_INVALID_HEADER");
    }
}
