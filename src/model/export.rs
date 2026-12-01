use std::path::PathBuf;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatExportScope {
    All,
    LastDays { days: u32 },
    LastMessages { count: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatExportOptions {
    pub scope: ChatExportScope,
    pub include_media: bool,
}

impl Default for ChatExportOptions {
    fn default() -> Self {
        Self {
            scope: ChatExportScope::LastDays { days: 30 },
            include_media: false,
        }
    }
}

impl ChatExportOptions {
    pub fn validate(self) -> Result<()> {
        match self.scope {
            ChatExportScope::LastDays { days } => {
                ensure!((1..=36_500).contains(&days), "Укажите от 1 до 36500 суток")
            }
            ChatExportScope::LastMessages { count } => {
                ensure!(count > 0, "Количество сообщений должно быть больше нуля")
            }
            ChatExportScope::All => {}
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChatExportPhase {
    #[default]
    Preparing,
    Messages,
    Media,
    Finalizing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatExportCounts {
    pub messages: u64,
    pub media_files: u64,
    pub media_bytes: u64,
    pub unavailable_media: u64,
    pub omitted_timed_messages: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ChatExportProgress {
    pub phase: ChatExportPhase,
    pub counts: ChatExportCounts,
    pub rendered: u64,
}

#[derive(Clone, Debug)]
pub struct ChatExportReport {
    pub directory: PathBuf,
    pub counts: ChatExportCounts,
}
