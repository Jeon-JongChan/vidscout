//! Runtime-independent human help and machine-readable CLI discovery.
//! Does not resolve dependencies, access the network, or create work directories.

use serde_json::{json, Value};
use crate::types::SCHEMA_VERSION;
use crate::config::{
    ToolKind, DEFAULT_MAX_TRANSFER_BYTES, DEFAULT_STT_TIMEOUT_MS, DEFAULT_TIMEOUT_MS,
    MAX_TRANSFER_ENV, STT_TIMEOUT_ENV, TIMEOUT_ENV,
};

pub fn help(command: Option<&str>) -> String {
    let details = match command {
        Some("search") => "Usage: vidscout search <query> [--limit N]\nSearch YouTube; limit defaults to 5 and must be positive.",
        Some("transcript") => "Usage: vidscout transcript <url> [--out DIR]\nExtract captions or, if absent/empty, transcribe audio locally.",
        Some("visual") => "Usage: vidscout visual <url> (--fast-storyboard | --stream-capture [--start SEC --end SEC] [--max-frames N] [--width PX] [--zoom]) [--out DIR]\nStart with a 320px, 16-frame full-range scan. Zoom requires explicit bounds and cannot cover the entire video.",
        Some("analyze-prep") => "Usage: vidscout analyze-prep <url> [--mode code|game|auto] [--out DIR]\nPrepare transcript plus visual evidence. Game: scan; code: storyboard; auto: storyboard, scan only when unavailable.",
        Some("doctor") => "Usage: vidscout doctor [--load-model]\nRun local dependency checks. --load-model explicitly performs a short, silent audio transcription to check that the model actually loads.",
        Some("schema") => "Usage: vidscout schema | --schema\nPrint the machine-readable CLI contract as JSON.",
        _ => "Usage: vidscout <command> [arguments]\nCommands: search, transcript, visual, analyze-prep, doctor, schema\nRun vidscout <command> --help for details.",
    };
    let transfer = match command {
        None | Some("visual" | "analyze-prep" | "doctor" | "schema") => format!(
            "\n{MAX_TRANSFER_ENV}: positive u64 bytes; default {DEFAULT_MAX_TRANSFER_BYTES}. Limits reserved original Range requests per stream-capture, not actual network traffic or STT."),
        _ => String::new(),
    };
    format!("vidscout {}\n{details}\nAnalysis, schema and doctor output JSON. Help (-h, --help) and --version output plain text. Analysis/doctor exits: 0 success, 2 partial, 1 error.{transfer}", env!("CARGO_PKG_VERSION"))
}

fn param(name: &str, kind: &str, required: bool, description: &str, properties: Value) -> Value {
    json!({"name":name,"type":kind,"required":required,"description":description,"constraints":properties})
}


/// Descriptive contract, not JSON Schema. The legacy fields/notes remain readable
/// by v1 clients; definitions/variants provide structured discovery for new consumers.
fn uint_field(minimum: u64, description: &str) -> Value {
    json!({"type":"integer","wire_type":"u64","minimum":minimum,
        "maximum_decimal":u64::MAX.to_string(),"description":description})
}

fn transfer_descriptor() -> Value {
    json!({
        "type":"object",
        "scope":"origin_range_requests_per_stream_capture",
        "actual_wire_traffic":false,
        "fields":{
            "limit_bytes":uint_field(1, "Configured per-call reservation limit; positive u64."),
            "reserved_bytes":uint_field(0, "Bytes charged before origin probe/block attempts, not refunded on failure or refresh."),
            "validated_bytes":uint_field(0, "Body bytes accepted after exact HTTP 206 range/size validation."),
            "requests":uint_field(0, "Number of reserved origin request attempts, including failures. Cache hits are not requests.")
        },
        "invariant":{"less_or_equal":["validated_bytes","reserved_bytes","limit_bytes"]},
        "cache_hits_counted":false,
        "reset_on_refresh":false,
        "excluded":["http_headers","tls","redirects","unvalidated_or_error_response_bodies",
            "socket_read_ahead","metadata","storyboard","captions","stt","yt_dlp_other_traffic"],
        "present_when":"visual.kind is stream-capture and at least one usable frame is retained",
        "all_frames_failed":{"visual":null,"budget_error_code":"TRANSFER_BUDGET_EXCEEDED",
            "note":"For budget exhaustion the error message gives reservation, limit and next request bytes; no transfer object if visual is null."},
        "integer_precision_note":"Counters are JSON integers; clients must preserve u64 precision, not round via IEEE-754 doubles."
    })
}

fn path_env(tool: ToolKind, default: &str) -> Value {
    json!({"type":"path","tool":tool.label(),"default_path":default,
        "default_relative_to":"executable_directory","resolution":"explicit_nonblank_else_default",
        "invalid":"TOOL_MISSING","required":"only when the corresponding operation uses this dependency"})
}

fn environment_descriptor() -> Value {
    json!({
        (MAX_TRANSFER_ENV): {
            "type":"integer","wire_type":"u64","minimum":1,"maximum_decimal":u64::MAX.to_string(),
            "default":DEFAULT_MAX_TRANSFER_BYTES,"unit":"bytes",
            "scope":"origin_range_requests_per_stream_capture","invalid":"INVALID_CONFIG",
            "default_when":"unset","actual_wire_traffic":false,
            "definition":"TransferStats"
        },
        (TIMEOUT_ENV): {"type":"integer","minimum":1,"maximum_decimal":u64::MAX.to_string(),
            "default":DEFAULT_TIMEOUT_MS,"unit":"milliseconds","scope":"external_tool_or_request","invalid":"use_default"},
        (STT_TIMEOUT_ENV): {"type":"integer","minimum":1,"maximum_decimal":u64::MAX.to_string(),
            "default":DEFAULT_STT_TIMEOUT_MS,"unit":"milliseconds","scope":"whisper_execution","invalid":"use_default"},
        (ToolKind::YtDlp.env_key()):path_env(ToolKind::YtDlp,"yt-dlp.exe"),
        (ToolKind::Ffmpeg.env_key()):path_env(ToolKind::Ffmpeg,"ffmpeg.exe"),
        (ToolKind::Whisper.env_key()):path_env(ToolKind::Whisper,"whisper-cli.exe"),
        (ToolKind::WhisperModel.env_key()):path_env(ToolKind::WhisperModel,"../models/ggml-base.bin")
    })
}

fn permissions_descriptor() -> Value {
    json!({
        "schema":{"network":false,"external_tools":false,"filesystem_write":false},
        "help":{"network":false,"external_tools":false,"filesystem_write":false},
        "version":{"network":false,"external_tools":false,"filesystem_write":false},
        "search":{"network":true,"external_tools":true,"filesystem_write":false,
            "filesystem_write_scope":"vidscout_managed_artifacts","run_directory_created":false,
            "external_tool_side_effects_possible":true,
            "tools":["yt-dlp"],"scope":"YouTube candidate metadata"},
        "transcript":{"network":true,"external_tools":true,"filesystem_write":true,
            "media_authorization_required":true,"tools":["yt-dlp","curl.exe (HTTPS only)"],
            "optional_stt_tools":["ffmpeg","whisper-cli","whisper-model"],
            "stt_audio_scope":"full audio-only stream; intermediate WAV may remain"},
        "visual":{"network":true,"external_tools":true,"filesystem_write":true,
            "media_authorization_required":true,
            "tools":["yt-dlp","curl.exe (HTTPS only)","ffmpeg (stream-capture only)"],
            "loopback_listener":"stream-capture only","loopback_address":"127.0.0.1"},
        "analyze-prep":{"network":true,"external_tools":true,"filesystem_write":true,
            "media_authorization_required":true,"combines":["transcript","visual"],"writes_manifest":true},
        "doctor":{"network":false,"network_scope":"vidscout_only","external_tools":true,
            "external_tool_side_effects_possible":true,"run_directory_created":false,
            "filesystem_write":"temporary probe only with --load-model",
            "filesystem_write_scope":"vidscout_managed_artifacts","temp_cleanup":"best_effort",
            "actual_model_load_default":false,"actual_model_load_option":"--load-model",
            "note":"Checks local configured executable capabilities; no video retrieval or automatic installation."}
    })
}

fn error_descriptors() -> Value {
    json!({
        "HTTP_403":{"category":"access_denied","refresh_allowed":false,
            "action":"Do not retry stream resolution as an expiry workaround; report denied access."},
        "SIGNATURE_EXPIRED":{"category":"stream_unavailable","http_status":410,"max_refresh_attempts":1,
            "refresh_condition":"Same authorization and selection, no observed HTTP_403.",
            "budget_reset":false},
        "TRANSFER_BUDGET_EXCEEDED":{"category":"transfer_limit",
            "result_statuses":["partial","error"],"budget_definition":"TransferStats",
            "action":"Use only retained artifacts; no automatic increase or full download."},
        "BOARD_UNAVAILABLE":{"category":"visual_unavailable","auto_scan_fallback":true},
        "RANGE_UNSUPPORTED":{"category":"range_rejected","full_download_fallback":false},
        "INVALID_CONFIG":{"category":"invalid_environment","action":"Correct configuration before analysis."},
        "INVALID_URL":{"category":"invalid_input","action":"Use supported single-video YouTube URL."},
        "UNSUPPORTED_URL":{"category":"invalid_input","action":"Reject live/upcoming/playlist metadata."},
        "MISSING_URL":{"category":"candidate_rejected","result_statuses":["partial","error"],
            "action":"Select only remaining valid search candidates."},
        "PARSE_ERROR":{"category":"malformed_source","stt_fallback_on_parse_error":false},
        "TOOL_MISSING":{"category":"dependency","action":"Check local setup; doctor may identify missing paths."},
        "LOW_RES_FALLBACK":{"category":"quality_limit","result_statuses":["partial"]},
        "INVALID_STORYBOARD_TIMING":{"category":"visual_timing_conflict","result_statuses":["partial","error"]},
        "INCOMPLETE_STORYBOARD_TIMING":{"category":"visual_timing_incomplete","result_statuses":["partial","error"]}
    })
}

pub fn schema(elapsed_ms: u128) -> Value {
    let url = param("url", "string", true, "Individual YouTube watch, shorts or youtu.be URL. No playlist or live input.", json!({"schemes":["https","http"],"hosts":["youtube.com","www.youtube.com","m.youtube.com","youtu.be"]}));
    let out = param("--out", "path", false, "Parent directory; a unique run directory is created.", json!({}));
    let artifact = json!({
        "type":"object",
        "fields": {"video":"{url,duration_sec,chapters?} | null","mode":"string | null",
            "run_dir":"absolute path | null","transcript":"{source,language,path,timing_path?} | null",
            "visual":"{kind:stream-capture,sheets,cells,start_sec,end_sec,profile,width,stream_height,grid,requested,captured,interval_sec,full_range,transfer} | {kind:fast-storyboard,sprites} | null"},
        "visual_variants":{
            "stream-capture":{"discriminator":{"field":"kind","value":"stream-capture"},
                "fields":{
                    "kind":{"type":"string","value":"stream-capture"},
                    "start_sec":{"type":"number"},"end_sec":{"type":"number"},
                    "profile":{"type":"string","values":["scan","zoom"]},
                    "width":{"type":"integer"},"stream_height":{"type":"integer","nullable":true},
                    "grid":{"type":"string"},"requested":{"type":"integer"},"captured":{"type":"integer"},
                    "interval_sec":{"type":"number"},"sheets":{"type":"array","items":"absolute_path"},
                    "cells":{"type":"array","items":{"index":"integer","target_sec":"number","sheet":"integer","cell":"integer","missing?":"boolean"}},
                    "full_range":{"type":"boolean","description":"Requested start/end span full duration; independent of captured count."},
                    "transfer":{"type":"object","definition":"TransferStats"}
                }},
            "fast-storyboard":{"discriminator":{"field":"kind","value":"fast-storyboard"},
                "fields":{"kind":{"type":"string","value":"fast-storyboard"},
                    "sprites":{"type":"array","items":{"path":"absolute_path","format_id":"string",
                        "rows":"integer | null","columns":"integer | null","start_sec":"number | null","end_sec":"number | null","approximate?":"boolean"}}}}
        },
        "visual_nullable":true,
        "notes": ["Paths name local artifacts. Inspect actual files before inference.",
            "Cell target_sec is the requested timestamp, not necessarily decoded PTS.",
            "full_range describes requested bounds, independent of captured count.",
            "Whisper provides timing_path when VTT output is produced; otherwise omit and do not invent times."]
    });
    json!({
        "schema_version": SCHEMA_VERSION,
        "command":"schema",
        "status":"ok",
        "elapsed_ms":elapsed_ms,
        "errors":[],
        "product_version":env!("CARGO_PKG_VERSION"),
        "format":"vidscout-cli-contract",
        "exit_codes":{"ok":0,"partial":2,"error":1},
        "exit_notes":{"ok":"Success, including zero search results.","partial":"Some usable result plus errors/warnings.","error":"No usable result."},
        "common_result_fields":{"schema_version":"integer","command":"string","status":["ok","partial","error"],"elapsed_ms":"integer","errors":"array of {stage,code,message,index?}"},
        "plain_text":["help","--help","-h","--version","-V"],
        "definitions":{"TransferStats":transfer_descriptor()},
        "environment":environment_descriptor(),
        "permissions":permissions_descriptor(),
        "permissions_note":"Describes VidScout-managed operations, not external tool caches or behavior. Requirements are not authorization. Only inspect material the user is authorized to use.",
        "error_codes":error_descriptors(),
        "error_codes_exhaustive":false,
        "commands":[
            {"name":"search","parameters":[
                param("query","string",true,"Nonblank keyword query.",json!({})),
                param("--limit","integer",false,"Candidate count.",json!({"minimum":1,"default":5}))],
                "result":{"type":"object","fields":{"results":"array of {title,channel?:string,view_count:nullable integer,duration_sec:nullable number,url}"}}},
            {"name":"transcript","parameters":[url.clone(),out.clone()],"result":artifact.clone()},
            {"name":"visual","parameters":[url.clone(),
                param("--fast-storyboard","boolean",false,"Low-cost storyboard sprites.",json!({"conflicts_with":"--stream-capture"})),
                param("--stream-capture","boolean",false,"Streaming capture; exactly one visual mode required.",json!({"conflicts_with":"--fast-storyboard"})),
                param("--start","number",false,"Clip start time, seconds.",json!({"minimum":0,"default":0,"requires":"--stream-capture"})),
                param("--end","number",false,"Clip end time, seconds.",json!({"exclusive_minimum":"start","maximum":"duration","default":"duration","requires":"--stream-capture"})),
                param("--max-frames","integer",false,"Requested frame count.",json!({"minimum":1,"maximum":100,"default":{"scan":16,"zoom":4},"requires":"--stream-capture"})),
                param("--width","integer",false,"Cell width. Width 640+ selects zoom.",json!({"minimum":256,"maximum":3840,"default":{"scan":320,"zoom":640},"requires":"--stream-capture"})),
                param("--zoom","boolean",false,"Narrow-range zoom; both boundaries required, width >= 640, full-range zoom forbidden.",json!({"requires":["--stream-capture","--start","--end"]})),out.clone()],"result":artifact.clone()},
            {"name":"analyze-prep",
                "modes":{
                    "game":{"visual":"stream-capture","transcript":true,"profile":"scan","width":320,"requested":16},
                    "code":{"visual":"fast-storyboard","transcript":true},
                    "auto":{"visual":"fast-storyboard","transcript":true,"fallback_on":"BOARD_UNAVAILABLE","fallback_to":"stream-capture"}
                },
                "parameters":[url,
                param("--mode","string",false,"Storyboards in code; full scan in game; auto uses storyboards, falls back only if unavailable.",json!({"enum":["code","game","auto"],"default":"auto"})),out],"result":artifact},
            {"name":"doctor","parameters":[param("--load-model","boolean",false,"Explicit local Whisper model load and short silent-audio execution test.",json!({"default":false}))],
             "result":{"type":"object","fields":{"checks":"array of {name,status,path?,detail}","settings":"object","model_load_requested":"boolean"}}},
            {"name":"schema","parameters":[],"result":{"type":"object","fields":{"commands":"array of command descriptors","product_version":"string","exit_codes":"object"}}}
        ]
    })
}

#[cfg(test)]
mod schema_tests {
    use super::*;
    use crate::{config::RuntimeConfig, types::TransferStats};
    use std::{path::PathBuf, time::Duration};

    #[test]
    fn transfer_descriptor_matches_actual_serialized_type_and_config_default() {
        let contract = schema(0);
        let fields = contract["definitions"]["TransferStats"]["fields"]
            .as_object().expect("structured transfer field definitions");
        let result = serde_json::to_value(TransferStats {
            limit_bytes: u64::MAX, reserved_bytes: u64::MAX - 1,
            validated_bytes: u64::MAX - 2, requests: 42,
        }).unwrap();
        let actual = result.as_object().unwrap();
        assert_eq!(fields.keys().collect::<Vec<_>>(), actual.keys().collect::<Vec<_>>());
        for (key, value) in actual {
            assert!(value.as_u64().is_some(), "{key} is not a JSON u64");
            assert_eq!(fields[key]["wire_type"], "u64");
            assert_eq!(fields[key]["maximum_decimal"], u64::MAX.to_string());
        }
        assert_eq!(result["limit_bytes"].as_u64(), Some(u64::MAX));
        let cfg=RuntimeConfig::with_paths(PathBuf::from("."),None,None,None,None,Duration::from_secs(1));
        assert_eq!(contract["environment"][MAX_TRANSFER_ENV]["default"].as_u64(),Some(cfg.max_transfer_bytes));
    }
}
