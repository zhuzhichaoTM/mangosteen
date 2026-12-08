//! Windows 路径约定实现（%APPDATA% / %LOCALAPPDATA%）。

use std::path::PathBuf;

use crate::identity::CONFIG_DIR;
use crate::paths::EnvLookup;

pub fn home_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(h) = env("MANGOSTEEN_HOME") {
        return PathBuf::from(h);
    }
    if let Some(p) = env("USERPROFILE") {
        return PathBuf::from(p);
    }
    env("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn config_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(p) = env("MANGOSTEEN_CONFIG_DIR") {
        return PathBuf::from(p);
    }
    env("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir(env).join("AppData").join("Roaming"))
        .join(CONFIG_DIR)
}

pub fn models_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(p) = env("MANGOSTEEN_MODELS_DIR") {
        return PathBuf::from(p);
    }
    env("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir(env).join("AppData").join("Local"))
        .join(CONFIG_DIR)
        .join("models")
}

pub fn cache_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(p) = env("MANGOSTEEN_CACHE_DIR") {
        return PathBuf::from(p);
    }
    env("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir(env).join("AppData").join("Local"))
        .join(CONFIG_DIR)
        .join("cache")
}

pub fn log_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(p) = env("MANGOSTEEN_LOG_DIR") {
        return PathBuf::from(p);
    }
    env("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir(env).join("AppData").join("Local"))
        .join(CONFIG_DIR)
        .join("logs")
}

pub fn system_config_dir() -> Option<PathBuf> {
    // Windows 无 /etc 这样的系统级配置目录概念
    None
}
