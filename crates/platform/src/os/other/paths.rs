//! 其他平台路径约定兜底实现（XDG 风格）。

use std::path::PathBuf;

use crate::identity::CONFIG_DIR;
use crate::paths::EnvLookup;

pub fn home_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(h) = env("MANGOSTEEN_HOME") {
        return PathBuf::from(h);
    }
    env("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn config_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(p) = env("MANGOSTEEN_CONFIG_DIR") {
        return PathBuf::from(p);
    }
    env("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir(env).join(".config"))
        .join(CONFIG_DIR)
}

pub fn models_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(p) = env("MANGOSTEEN_MODELS_DIR") {
        return PathBuf::from(p);
    }
    env("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir(env).join(".local").join("share"))
        .join(CONFIG_DIR)
        .join("models")
}

pub fn cache_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(p) = env("MANGOSTEEN_CACHE_DIR") {
        return PathBuf::from(p);
    }
    env("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir(env).join(".cache"))
        .join(CONFIG_DIR)
}

pub fn log_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(p) = env("MANGOSTEEN_LOG_DIR") {
        return PathBuf::from(p);
    }
    env("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir(env).join(".local").join("state"))
        .join(CONFIG_DIR)
        .join("log")
}

pub fn system_config_dir() -> Option<PathBuf> {
    Some(PathBuf::from("/etc").join(CONFIG_DIR))
}
