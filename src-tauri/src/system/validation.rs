use crate::system::paths::{
    canonical_user_directory, validate_path_text,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use url::Url;

const MAX_ARGS: usize = 128;
const MAX_ARG_LENGTH: usize = 16_384;
const MAX_TOTAL_ARGS_LENGTH: usize = 131_072;
const MAX_URL_LENGTH: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubtitleTool {
    Ffmpeg,
    Ffprobe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolKind {
    Subtitle(SubtitleTool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AllowedTool {
    pub(crate) name: String,
    pub(crate) kind: ToolKind,
}

impl AllowedTool {
    pub(crate) fn from_name(value: &str) -> Option<Self> {
        let name = normalize_executable_name(value)?;
        let kind = match name.as_str() {
            "ffmpeg" => ToolKind::Subtitle(SubtitleTool::Ffmpeg),
            "ffprobe" => ToolKind::Subtitle(SubtitleTool::Ffprobe),
            _ => return None,
        };
        Some(Self { name, kind })
    }

    pub(crate) fn from_path(path: &Path) -> Option<Self> {
        Self::from_name(&path.file_name()?.to_string_lossy())
    }
}

fn normalize_executable_name(value: &str) -> Option<String> {
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    let name = lower.strip_suffix(".exe").unwrap_or(&lower);
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_whitespace)
            && !matches!(name, "quicktime player" | "elmedia player")
    {
        return None;
    }
    Some(name.to_owned())
}

pub(crate) fn valid_process_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 96
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub(crate) fn validate_tool_command(value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > 32_767 || value.chars().any(char::is_control) {
        return Err("Некорректная команда".to_owned());
    }
    if Path::new(value).is_absolute() {
        validate_path_text(value)?;
        let path = std::fs::canonicalize(value).map_err(|_| "Инструмент не найден".to_owned())?;
        if !path.is_file() || AllowedTool::from_path(&path).is_none() {
            return Err("Команда не входит в список разрешённых инструментов".to_owned());
        }
        return Ok(());
    }
    if value.contains(['/', '\\']) || value.contains("://") {
        return Err("Нужно имя инструмента или абсолютный путь".to_owned());
    }
    AllowedTool::from_name(value)
        .map(|_| ())
        .ok_or_else(|| "Команда не входит в список разрешённых инструментов".to_owned())
}

pub(crate) fn resolve_tool(value: &str) -> Result<(PathBuf, AllowedTool), String> {
    validate_tool_command(value)?;
    let path = if Path::new(value).is_absolute() {
        std::fs::canonicalize(value).map_err(|_| "Инструмент не найден".to_owned())?
    } else {
        let resolved = which::which(value).map_err(|_| "Инструмент не найден".to_owned())?;
        std::fs::canonicalize(resolved).map_err(|_| "Инструмент не найден".to_owned())?
    };
    if !path.is_file() {
        return Err("Инструмент не является файлом".to_owned());
    }
    let tool = AllowedTool::from_path(&path)
        .ok_or_else(|| "Исполняемый файл не входит в allowlist".to_owned())?;
    Ok((path, tool))
}

pub(crate) fn validate_http_url(value: &str) -> Result<Url, String> {
    if value.is_empty() || value.len() > MAX_URL_LENGTH {
        return Err("Некорректная длина URL".to_owned());
    }
    if value
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err("URL содержит недопустимые символы".to_owned());
    }
    let has_authority = value.split_once("://").is_some_and(|(_, rest)| {
        rest.split(['/', '?', '#'])
            .next()
            .is_some_and(|part| !part.is_empty())
    });
    if !has_authority {
        return Err("HTTP(S)-URL должен содержать адрес сервера".to_owned());
    }
    let url = Url::parse(value).map_err(|_| "Некорректный URL".to_owned())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Разрешены только HTTP(S)-адреса без логина и пароля".to_owned());
    }
    Ok(url)
}

fn validate_nonnegative_number(value: &str, maximum: f64) -> Result<(), String> {
    let number = value
        .parse::<f64>()
        .map_err(|_| "Некорректное число".to_owned())?;
    if !number.is_finite() || number < 0.0 || number > maximum {
        return Err("Число вне допустимого диапазона".to_owned());
    }
    Ok(())
}

fn valid_stream_map(value: &str) -> bool {
    let mut parts = value.split(':');
    let first = parts.next();
    let second = parts.next();
    let third = parts.next();
    if parts.next().is_some() {
        return false;
    }
    let valid_index = |value: &str| {
        !value.is_empty()
            && value.len() <= 3
            && value.bytes().all(|byte| byte.is_ascii_digit())
            && value.parse::<u16>().is_ok_and(|number| number <= 255)
    };
    match (first, second, third) {
        (Some("0"), Some(index), None) => valid_index(index),
        (Some("0"), Some("s"), Some(index)) => valid_index(index),
        (Some("s"), Some(index), None) => valid_index(index),
        _ => false,
    }
}

fn validate_protocol_whitelist(value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > 128 {
        return Err("Некорректный список протоколов".to_owned());
    }
    let protocols = value.split(',').collect::<Vec<_>>();
    if protocols.is_empty()
        || !protocols
            .iter()
            .any(|protocol| matches!(*protocol, "http" | "https"))
        || !protocols
            .iter()
            .all(|protocol| matches!(*protocol, "http" | "https" | "tcp" | "tls"))
    {
        return Err("Разрешены только HTTP(S), TCP и TLS".to_owned());
    }
    Ok(())
}

fn validate_show_entries(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 256
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'=' | b',' | b':'))
    {
        return Err("Некорректный список полей".to_owned());
    }
    Ok(())
}

fn subtitle_option(
    tool: SubtitleTool,
    name: &str,
    value: Option<&str>,
    state: &mut SubtitleState,
) -> Result<(), String> {
    let is_flag = match name {
        "-nostdin" | "-hide_banner" | "-vn" | "-an" => true,
        "-show_streams" | "-show_format" | "-count_frames" => tool == SubtitleTool::Ffprobe,
        _ => false,
    };
    if is_flag {
        return if value.is_none() {
            Ok(())
        } else {
            Err("Этот параметр не принимает значение".to_owned())
        };
    }

    let value = value.ok_or_else(|| "Отсутствует значение параметра".to_owned())?;
    match name {
        "-v" | "-loglevel" => {
            if !matches!(value, "quiet" | "error" | "warning") {
                return Err("Недопустимый уровень журнала".to_owned());
            }
        }
        "-protocol_whitelist" => {
            validate_protocol_whitelist(value)?;
            state.protocol_whitelist = true;
        }
        "-rw_timeout" => {
            let timeout = value
                .parse::<u32>()
                .map_err(|_| "Некорректный тайм-аут".to_owned())?;
            if timeout == 0 || timeout > 60_000_000 {
                return Err("Тайм-аут вне допустимого диапазона".to_owned());
            }
        }
        "-ss" | "-t" => validate_nonnegative_number(value, 604_800.0)?,
        "-f" => {
            if !matches!(value, "matroska" | "webm" | "webvtt" | "json" | "null") {
                return Err("Недопустимый формат".to_owned());
            }
        }
        "-i" => {
            validate_http_url(value)?;
            state.inputs += 1;
        }
        "-map" => {
            if !valid_stream_map(value) {
                return Err("Недопустимая дорожка".to_owned());
            }
        }
        "-c:s" => {
            if !matches!(value, "webvtt" | "srt" | "ass") {
                return Err("Недопустимый кодек субтитров".to_owned());
            }
        }
        "-of" => {
            if !matches!(value, "json" | "default") {
                return Err("Недопустимый формат вывода".to_owned());
            }
        }
        "-select_streams" => {
            if !matches!(value, "s" | "s:0" | "v:0" | "a:0") {
                return Err("Недопустимый выбор дорожки".to_owned());
            }
        }
        "-show_entries" => validate_show_entries(value)?,
        "-flush_packets" => {
            if !matches!(value, "0" | "1") {
                return Err("Недопустимое значение".to_owned());
            }
        }
        _ => return Err("Параметр ffmpeg/ffprobe не входит в allowlist".to_owned()),
    }
    Ok(())
}

#[derive(Default)]
struct SubtitleState {
    protocol_whitelist: bool,
    inputs: usize,
    outputs: usize,
}

fn validate_subtitle_args(tool: SubtitleTool, args: &[String]) -> Result<(), String> {
    let mut state = SubtitleState::default();
    let mut index = 0;
    while index < args.len() {
        let argument = &args[index];
        if argument == "pipe:1" {
            state.outputs += 1;
            if state.outputs > 1 {
                return Err("Разрешён только вывод pipe:1".to_owned());
            }
        } else if argument.starts_with('-') {
            let (name, inline) = argument
                .split_once('=')
                .map_or((argument.as_str(), None), |(name, value)| {
                    (name, Some(value))
                });
            let takes_value = matches!(
                name,
                "-v" | "-loglevel"
                    | "-protocol_whitelist"
                    | "-rw_timeout"
                    | "-ss"
                    | "-t"
                    | "-f"
                    | "-i"
                    | "-map"
                    | "-c:s"
                    | "-of"
                    | "-select_streams"
                    | "-show_entries"
                    | "-flush_packets"
            );
            let value = if let Some(value) = inline {
                Some(value)
            } else if takes_value {
                index += 1;
                args.get(index).map(String::as_str)
            } else {
                None
            };
            subtitle_option(tool, name, value, &mut state)?;
        } else {
            return Err(
                "ffmpeg/ffprobe принимают только проверенные параметры и pipe:1".to_owned(),
            );
        }
        index += 1;
    }
    if !state.protocol_whitelist || state.inputs != 1 {
        return Err("Нужен один HTTP(S)-вход и безопасный protocol_whitelist".to_owned());
    }
    if tool == SubtitleTool::Ffmpeg && state.outputs != 1 {
        return Err("Вывод ffmpeg разрешён только в pipe:1".to_owned());
    }
    if tool == SubtitleTool::Ffprobe && state.outputs != 0 {
        return Err("ffprobe не принимает файл вывода".to_owned());
    }
    Ok(())
}

pub(crate) fn validate_tool_args(
    tool: &AllowedTool,
    args: &[String],
    _roots: &[PathBuf],
) -> Result<(), String> {
    if args.len() > MAX_ARGS {
        return Err("Слишком много аргументов".to_owned());
    }
    let total = args
        .iter()
        .try_fold(0usize, |total, argument| total.checked_add(argument.len()));
    if total.map_or(true, |length| length > MAX_TOTAL_ARGS_LENGTH) {
        return Err("Слишком большой объём аргументов".to_owned());
    }
    for argument in args {
        if argument.is_empty()
            || argument.len() > MAX_ARG_LENGTH
            || argument.chars().any(|character| character.is_control())
        {
            return Err("Некорректный аргумент".to_owned());
        }
    }
    match tool.kind {
        ToolKind::Subtitle(tool) => validate_subtitle_args(tool, args),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SpawnOptions {
    #[serde(default)]
    pub(crate) shell: Option<bool>,
    #[serde(default)]
    pub(crate) detached: Option<bool>,
    #[serde(default)]
    pub(crate) cwd: Option<String>,
    #[serde(default)]
    pub(crate) windows_hide: Option<bool>,
    #[serde(default)]
    pub(crate) stdio: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) env: BTreeMap<String, String>,
}

impl Default for SpawnOptions {
    fn default() -> Self {
        Self {
            shell: None,
            detached: None,
            cwd: None,
            windows_hide: None,
            stdio: None,
            env: BTreeMap::new(),
        }
    }
}

pub(crate) fn validate_spawn_options(
    options: &SpawnOptions,
    roots: &[PathBuf],
) -> Result<Option<PathBuf>, String> {
    if options.shell == Some(true) || options.detached == Some(true) {
        return Err("shell и detached запрещены".to_owned());
    }
    if let Some(stdio) = &options.stdio {
        if stdio.len() != 3
            || !matches!(stdio[0].as_str(), "ignore" | "pipe")
            || !matches!(stdio[1].as_str(), "pipe")
            || !matches!(stdio[2].as_str(), "pipe")
        {
            return Err("stdout и stderr должны использовать pipe".to_owned());
        }
    }
    let cwd = options
        .cwd
        .as_deref()
        .map(|path| canonical_user_directory(path, roots))
        .transpose()?;
    for (name, value) in &options.env {
        let allowed = matches!(
            name.to_ascii_uppercase().as_str(),
            "HTTP_PROXY" | "HTTPS_PROXY" | "NO_PROXY" | "LANG" | "LC_ALL" | "LC_CTYPE"
        );
        if !allowed || value.len() > 4096 || value.chars().any(char::is_control) {
            return Err("Переопределение этой переменной среды запрещено".to_owned());
        }
        if matches!(
            name.to_ascii_uppercase().as_str(),
            "HTTP_PROXY" | "HTTPS_PROXY"
        ) {
            validate_http_url(value)?;
        }
    }
    Ok(cwd)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEGACY_SUBTITLE_ARGS: &[&str] = &[
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-protocol_whitelist",
        "http,https,tcp,tls",
        "-rw_timeout",
        "15000000",
        "-ss",
        "12.5",
        "-f",
        "matroska",
        "-i",
        "https://media.example/video.mkv",
        "-t",
        "90",
        "-map",
        "0:2",
        "-vn",
        "-an",
        "-c:s",
        "webvtt",
        "-flush_packets",
        "1",
        "-f",
        "webvtt",
        "pipe:1",
    ];

    #[test]
    fn process_ids_cannot_inject_event_names() {
        for value in ["abc123", "sub-title_1", "a", &"x".repeat(96)] {
            assert!(valid_process_id(value));
        }
        for value in ["", "a/b", "a b", "a\0b", "событие", &"x".repeat(97)] {
            assert!(!valid_process_id(value));
        }
    }

    #[test]
    fn only_subtitle_tools_are_allowed() {
        for name in ["ffmpeg", "ffprobe.exe"] {
            assert!(AllowedTool::from_name(name).is_some());
        }
        for name in ["vlc", "mpv", "mpc-hc64.exe", "mpc-be", "potplayer", "iina", "cmd", "powershell", "torrserver", "vlc.bat"] {
            assert!(AllowedTool::from_name(name).is_none(), "accepted {name}");
        }
    }

    #[test]
    fn legacy_subtitle_argument_list_is_accepted() {
        let args = LEGACY_SUBTITLE_ARGS
            .iter()
            .map(|value| (*value).to_owned())
            .collect::<Vec<_>>();
        assert!(validate_tool_args(&AllowedTool::from_name("ffmpeg").unwrap(), &args, &[]).is_ok());
    }

    #[test]
    fn subtitle_tools_cannot_read_local_files_or_write_arbitrary_outputs() {
        let cases = [
            vec![
                "-protocol_whitelist",
                "file,http",
                "-i",
                "https://example.com/a",
                "pipe:1",
            ],
            vec![
                "-protocol_whitelist",
                "http",
                "-i",
                "file:///etc/passwd",
                "pipe:1",
            ],
            vec![
                "-protocol_whitelist",
                "http",
                "-i",
                "https://example.com/a",
                "C:\\out.srt",
            ],
            vec![
                "-protocol_whitelist",
                "http",
                "-i",
                "https://example.com/a",
                "-y",
                "pipe:1",
            ],
            vec![
                "-protocol_whitelist",
                "http",
                "-i",
                "https://example.com/a",
                "-filter_complex",
                "script",
                "pipe:1",
            ],
        ];
        for case in cases {
            let args = case.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert!(
                validate_tool_args(&AllowedTool::from_name("ffmpeg").unwrap(), &args, &[]).is_err()
            );
        }
    }

    #[test]
    fn spawn_options_do_not_accept_node_shell_features() {
        let roots = Vec::new();
        let shell: SpawnOptions =
            serde_json::from_value(serde_json::json!({"shell": true})).unwrap();
        assert!(validate_spawn_options(&shell, &roots).is_err());
        let detached: SpawnOptions =
            serde_json::from_value(serde_json::json!({"detached": true})).unwrap();
        assert!(validate_spawn_options(&detached, &roots).is_err());
        let environment: SpawnOptions =
            serde_json::from_value(serde_json::json!({"env": {"PATH": "C:\\evil"}})).unwrap();
        assert!(validate_spawn_options(&environment, &roots).is_err());
        let safe: SpawnOptions = serde_json::from_value(serde_json::json!({
            "shell": false,
            "windowsHide": true,
            "stdio": ["ignore", "pipe", "pipe"],
            "env": {"HTTPS_PROXY": "http://127.0.0.1:8080"}
        }))
        .unwrap();
        assert!(validate_spawn_options(&safe, &roots).is_ok());
    }

    #[test]
    fn http_urls_require_host_and_reject_credentials_and_controls() {
        assert!(validate_http_url("https://example.com/media?a=1&b=2").is_ok());
        for value in [
            "https:///missing",
            "file:///tmp/a",
            "javascript:alert(1)",
            "https://user:pass@example.com",
            "https://example.com/\nfoo",
        ] {
            assert!(validate_http_url(value).is_err(), "accepted {value:?}");
        }
    }

}
