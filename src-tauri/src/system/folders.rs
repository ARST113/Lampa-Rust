use crate::error::AppError;
use crate::state::AppState;
use crate::system::models::FolderOpenResult;
use crate::system::paths::{
    canonical_roots, canonical_user_directory, display_path, validate_path_text,
};
use std::path::{Path, PathBuf};
use tauri::{Manager, State, WebviewWindow};

fn is_managed_torrserver_directory(canonical: &Path, managed: Option<&Path>) -> bool {
    let Some(managed) = managed else {
        return false;
    };
    let Ok(metadata) = std::fs::symlink_metadata(managed) else {
        return false;
    };
    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
        return false;
    }
    let (Some(parent), Some(name)) = (managed.parent(), managed.file_name()) else {
        return false;
    };
    parent
        .canonicalize()
        .is_ok_and(|parent| canonical == parent.join(name))
}

fn directory_for_open(
    value: &str,
    roots: &[PathBuf],
    managed_torrserver_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    match canonical_user_directory(value, roots) {
        Ok(directory) => return Ok(directory),
        Err(error) if error != "Открытие этой папки запрещено" => {
            return Err(error)
        }
        Err(_) => {}
    }
    let canonical = std::fs::canonicalize(value).map_err(|_| "Папка не существует".to_owned())?;
    if is_managed_torrserver_directory(&canonical, managed_torrserver_dir) {
        return Ok(canonical);
    }
    Err("Открытие этой папки запрещено".to_owned())
}

#[tauri::command]
pub async fn folder_open(
    path: String,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<FolderOpenResult, AppError> {
    state.require_trusted(&window)?;
    if path.is_empty() {
        return Ok(FolderOpenResult::failed("Путь не указан"));
    }
    #[cfg(target_os = "android")]
    {
        let _ = path;
        return Ok(FolderOpenResult::failed(
            "Открытие локальных папок не поддерживается на Android",
        ));
    }
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        let roots = canonical_roots(window.app_handle());
        // Portable Lampa keeps its managed TorrServer directory beside the
        // executable, outside the operating system's standard app-data root.
        let managed = crate::store::app_data_dir(window.app_handle())
            .ok()
            .map(|root| root.join("torrserver"));
        let canonical =
            match directory_for_open(&path, &roots, managed.as_deref()) {
                Ok(path) => path,
                Err(error) => return Ok(FolderOpenResult::failed(error)),
            };
        let display = display_path(&canonical);
        let opened = tokio::task::spawn_blocking(move || opener::open(canonical))
            .await
            .map_err(|error| format!("Не удалось открыть папку: {error}"))
            .and_then(|result| {
                result.map_err(|error| format!("Не удалось открыть папку: {error}"))
            });
        match opened {
            Ok(()) => Ok(FolderOpenResult::opened(display)),
            Err(error) => Ok(FolderOpenResult::failed(error)),
        }
    }
}

#[tauri::command]
pub fn fs_exists_sync(
    file_path: String,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    state.require_trusted(&window)?;
    if file_path.is_empty()
        || file_path.len() > 32_767
        || file_path.contains("://")
        || file_path.chars().any(char::is_control)
    {
        return Ok(false);
    }
    let path = std::path::Path::new(&file_path);
    if path.is_absolute() {
        // Metadata only: never open or return file contents.
        return Ok(validate_path_text(&file_path).is_ok() && std::fs::metadata(path).is_ok());
    }
    if file_path.len() > 256 || file_path.contains(['/', '\\']) {
        return Ok(false);
    }
    Ok(which::which(&file_path).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existence_bridge_rejects_urls_and_control_characters() {
        assert!(validate_path_text("https://example.com").is_err());
        assert!(validate_path_text("C:\\bad\npath").is_err());
        assert!(validate_path_text("relative\\file").is_err());
    }

    #[test]
    fn folder_error_messages_match_legacy_for_invalid_inputs() {
        assert_eq!(
            serde_json::to_value(FolderOpenResult::failed("Путь не указан")).unwrap(),
            serde_json::json!({"success": false, "error": "Путь не указан"})
        );
        assert_eq!(
            serde_json::to_value(FolderOpenResult::failed("Папка не существует")).unwrap(),
            serde_json::json!({"success": false, "error": "Папка не существует"})
        );
        assert_eq!(
            serde_json::to_value(FolderOpenResult::failed(
                "Указанный путь не является папкой"
            ))
            .unwrap(),
            serde_json::json!({"success": false, "error": "Указанный путь не является папкой"})
        );
    }

    #[test]
    fn managed_torrserver_directory_is_the_only_extra_managed_directory() {
        let temp = tempfile::tempdir().unwrap();
        let managed = temp.path().join("LampaData").join("torrserver");
        let unrelated = temp.path().join("LampaData").join("private");
        std::fs::create_dir_all(&managed).unwrap();
        std::fs::create_dir_all(&unrelated).unwrap();
        assert_eq!(
            directory_for_open(managed.to_str().unwrap(), &[], Some(&managed)).unwrap(),
            managed.canonicalize().unwrap()
        );
        assert!(
            directory_for_open(unrelated.to_str().unwrap(), &[], Some(&managed)).is_err()
        );
        assert!(directory_for_open(managed.to_str().unwrap(), &[], None).is_err());
    }
}
