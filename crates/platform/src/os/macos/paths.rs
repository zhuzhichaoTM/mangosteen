//! macOS 路径约定实现（~/Library）。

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
    home_dir(env)
        .join("Library")
        .join("Application Support")
        .join(CONFIG_DIR)
}

pub fn models_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(p) = env("MANGOSTEEN_MODELS_DIR") {
        return PathBuf::from(p);
    }
    home_dir(env)
        .join("Library")
        .join("Application Support")
        .join(CONFIG_DIR)
        .join("models")
}

pub fn cache_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(p) = env("MANGOSTEEN_CACHE_DIR") {
        return PathBuf::from(p);
    }
    home_dir(env)
        .join("Library")
        .join("Caches")
        .join(CONFIG_DIR)
}

pub fn log_dir(env: EnvLookup<'_>) -> PathBuf {
    if let Some(p) = env("MANGOSTEEN_LOG_DIR") {
        return PathBuf::from(p);
    }
    home_dir(env).join("Library").join("Logs").join(CONFIG_DIR)
}

pub fn system_config_dir() -> Option<PathBuf> {
    Some(PathBuf::from("/etc").join(CONFIG_DIR))
}
