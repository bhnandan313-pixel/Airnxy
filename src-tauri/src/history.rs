use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
pub use copilot_brain::ActionStepRecord;
use copilot_brain::AgentMode;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const MAX_HISTORY_ENTRIES: usize = 50;

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryStatus {
    Completed,
    Failed,
    Aborted,
    Paused,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionHistoryEntry {
    pub id: String,
    pub prompt: String,
    pub mode: AgentMode,
    pub status: HistoryStatus,
    pub total_latency_ms: u64,
    pub created_at_ms: u64,
    pub steps: Vec<ActionStepRecord>,
    #[serde(default)]
    pub final_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedStep {
    #[serde(flatten)]
    step: ActionStepRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thumbnail_file: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedHistoryEntry {
    id: String,
    prompt: String,
    mode: AgentMode,
    status: HistoryStatus,
    total_latency_ms: u64,
    created_at_ms: u64,
    steps: Vec<PersistedStep>,
    #[serde(default)]
    final_message: Option<String>,
}

pub fn history_file_path() -> PathBuf {
    llm_providers::storage::app_config_dir().join("history.json")
}

pub fn thumbnails_dir_path() -> PathBuf {
    llm_providers::storage::app_config_dir().join("thumbnails")
}

pub struct ActionHistoryStore {
    history_path: PathBuf,
    thumbnails_dir: PathBuf,
    entries: RwLock<Vec<PersistedHistoryEntry>>,
}

impl ActionHistoryStore {
    pub fn load_default() -> Self {
        Self::load_in(history_file_path(), thumbnails_dir_path())
    }

    pub fn load_in(history_path: PathBuf, thumbnails_dir: PathBuf) -> Self {
        let mut entries = fs::read_to_string(&history_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<PersistedHistoryEntry>>(&raw).ok())
            .unwrap_or_default();
        if entries.len() > MAX_HISTORY_ENTRIES {
            entries.truncate(MAX_HISTORY_ENTRIES);
        }
        Self {
            history_path,
            thumbnails_dir,
            entries: RwLock::new(entries),
        }
    }

    pub fn record(&self, entry: ActionHistoryEntry) -> Result<ActionHistoryEntry, String> {
        let entry_id = if entry.id.trim().is_empty() {
            Uuid::new_v4().to_string()
        } else {
            entry.id.clone()
        };

        let mut persisted_steps = Vec::with_capacity(entry.steps.len());
        for mut step in entry.steps {
            let thumb_file = if let Some(data_url) = step.thumbnail_data_url.take() {
                self.write_thumbnail_from_data_url(&entry_id, step.step_index, &data_url)
            } else {
                None
            };
            persisted_steps.push(PersistedStep {
                step,
                thumbnail_file: thumb_file,
            });
        }

        let persisted_entry = PersistedHistoryEntry {
            id: entry_id,
            prompt: entry.prompt,
            mode: entry.mode,
            status: entry.status,
            total_latency_ms: entry.total_latency_ms,
            created_at_ms: entry.created_at_ms,
            steps: persisted_steps,
            final_message: entry.final_message,
        };

        let hydrated = self.hydrate_entry(&persisted_entry);

        let evicted: Vec<PersistedHistoryEntry> = {
            let mut guard = self
                .entries
                .write()
                .map_err(|_| "Action history lock poisoned".to_string())?;
            guard.insert(0, persisted_entry);
            let mut removed = Vec::new();
            while guard.len() > MAX_HISTORY_ENTRIES {
                if let Some(old) = guard.pop() {
                    removed.push(old);
                }
            }
            save_json(&self.history_path, &*guard)?;
            removed
        };

        for old in evicted {
            self.delete_entry_thumbnails(&old);
        }

        Ok(hydrated)
    }

    pub fn list(&self) -> Result<Vec<ActionHistoryEntry>, String> {
        let guard = self
            .entries
            .read()
            .map_err(|_| "Action history lock poisoned".to_string())?;
        Ok(guard.iter().map(|e| self.hydrate_entry(e)).collect())
    }

    pub fn get(&self, id: &str) -> Result<Option<ActionHistoryEntry>, String> {
        let guard = self
            .entries
            .read()
            .map_err(|_| "Action history lock poisoned".to_string())?;
        Ok(guard
            .iter()
            .find(|e| e.id == id)
            .map(|e| self.hydrate_entry(e)))
    }

    pub fn clear(&self) -> Result<(), String> {
        let removed: Vec<PersistedHistoryEntry> = {
            let mut guard = self
                .entries
                .write()
                .map_err(|_| "Action history lock poisoned".to_string())?;
            let prev = std::mem::take(&mut *guard);
            save_json(&self.history_path, &*guard)?;
            prev
        };

        for old in removed {
            self.delete_entry_thumbnails(&old);
        }
        Ok(())
    }

    fn write_thumbnail_from_data_url(
        &self,
        entry_id: &str,
        step_index: usize,
        data_url: &str,
    ) -> Option<String> {
        let b64 = data_url
            .strip_prefix("data:image/jpeg;base64,")
            .or_else(|| data_url.split_once("base64,").map(|(_, tail)| tail))?;
        let bytes = BASE64_STANDARD.decode(b64.trim()).ok()?;
        if fs::create_dir_all(&self.thumbnails_dir).is_err() {
            return None;
        }
        let safe_id: String = entry_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let file_name = format!("{safe_id}_step{step_index}.jpg");
        let path = self.thumbnails_dir.join(&file_name);
        fs::write(path, bytes).ok()?;
        Some(file_name)
    }

    fn hydrate_entry(&self, entry: &PersistedHistoryEntry) -> ActionHistoryEntry {
        let steps = entry
            .steps
            .iter()
            .map(|ps| {
                let mut step = ps.step.clone();
                if step.thumbnail_data_url.is_none() {
                    if let Some(ref fname) = ps.thumbnail_file {
                        let path = self.thumbnails_dir.join(fname);
                        if let Ok(bytes) = fs::read(path) {
                            step.thumbnail_data_url = Some(format!(
                                "data:image/jpeg;base64,{}",
                                BASE64_STANDARD.encode(bytes)
                            ));
                        }
                    }
                }
                step
            })
            .collect();

        ActionHistoryEntry {
            id: entry.id.clone(),
            prompt: entry.prompt.clone(),
            mode: entry.mode,
            status: entry.status,
            total_latency_ms: entry.total_latency_ms,
            created_at_ms: entry.created_at_ms,
            steps,
            final_message: entry.final_message.clone(),
        }
    }

    fn delete_entry_thumbnails(&self, entry: &PersistedHistoryEntry) {
        for ps in &entry.steps {
            if let Some(ref fname) = ps.thumbnail_file {
                let _ = fs::remove_file(self.thumbnails_dir.join(fname));
            }
        }
    }
}

// ============================================================================
// Saved Workflows / Macros Store
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedWorkflow {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub prompt: String,
    pub mode: AgentMode,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub last_run_ms: Option<u64>,
}

pub fn workflows_file_path() -> PathBuf {
    llm_providers::storage::app_config_dir().join("workflows.json")
}

pub struct WorkflowStore {
    path: PathBuf,
    workflows: RwLock<Vec<SavedWorkflow>>,
}

impl WorkflowStore {
    pub fn load_default() -> Self {
        Self::load_in(workflows_file_path())
    }

    pub fn load_in(path: PathBuf) -> Self {
        let workflows = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<SavedWorkflow>>(&raw).ok())
            .unwrap_or_default();
        Self {
            path,
            workflows: RwLock::new(workflows),
        }
    }

    pub fn list(&self) -> Result<Vec<SavedWorkflow>, String> {
        let guard = self
            .workflows
            .read()
            .map_err(|_| "Workflow store lock poisoned".to_string())?;
        Ok(guard.clone())
    }

    pub fn save(&self, mut workflow: SavedWorkflow) -> Result<Vec<SavedWorkflow>, String> {
        if workflow.name.trim().is_empty() {
            return Err("Workflow name cannot be empty".to_string());
        }
        if workflow.prompt.trim().is_empty() {
            return Err("Workflow prompt cannot be empty".to_string());
        }

        if workflow.id.trim().is_empty() {
            workflow.id = Uuid::new_v4().to_string();
        }
        if workflow.created_at_ms == 0 {
            workflow.created_at_ms = now_unix_ms();
        }

        let mut guard = self
            .workflows
            .write()
            .map_err(|_| "Workflow store lock poisoned".to_string())?;

        if let Some(existing) = guard.iter_mut().find(|w| w.id == workflow.id) {
            *existing = workflow;
        } else {
            guard.insert(0, workflow);
        }

        save_json(&self.path, &*guard)?;
        Ok(guard.clone())
    }

    pub fn delete(&self, id: &str) -> Result<Vec<SavedWorkflow>, String> {
        let mut guard = self
            .workflows
            .write()
            .map_err(|_| "Workflow store lock poisoned".to_string())?;
        guard.retain(|w| w.id != id);
        save_json(&self.path, &*guard)?;
        Ok(guard.clone())
    }
}

fn save_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating storage directory: {e}"))?;
    }
    let json =
        serde_json::to_string_pretty(value).map_err(|e| format!("Failed serializing JSON: {e}"))?;
    fs::write(path, json).map_err(|e| format!("Failed writing {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use llm_providers::ProviderKind;

    fn sample_step(idx: usize, with_thumb: bool) -> ActionStepRecord {
        ActionStepRecord {
            step_index: idx,
            tool_name: "click".to_string(),
            summary: format!("Step {idx}"),
            provider: ProviderKind::OllamaLocal,
            model: "qwen3.5:4b".to_string(),
            latency_ms: 42,
            ok: true,
            thumbnail_data_url: with_thumb
                .then(|| "data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/2w==".to_string()),
            timestamp_ms: 1_700_000_000_000 + idx as u64,
        }
    }

    #[test]
    fn history_store_caps_at_50_entries_and_persists_local_thumbnails() {
        let temp_dir = std::env::temp_dir().join(format!("airnxy-hist-{}", Uuid::new_v4()));
        let history_path = temp_dir.join("history.json");
        let thumbs_dir = temp_dir.join("thumbnails");
        let store = ActionHistoryStore::load_in(history_path.clone(), thumbs_dir.clone());

        for i in 0..55 {
            store
                .record(ActionHistoryEntry {
                    id: format!("run-{i}"),
                    prompt: format!("Task {i}"),
                    mode: AgentMode::Act,
                    status: HistoryStatus::Completed,
                    total_latency_ms: 100,
                    created_at_ms: 1_700_000_000_000 + i as u64,
                    steps: vec![sample_step(1, true)],
                    final_message: Some("Done".to_string()),
                })
                .unwrap();
        }

        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 50);
        assert_eq!(listed[0].id, "run-54");
        assert_eq!(listed[49].id, "run-5");
        assert!(listed[0].steps[0]
            .thumbnail_data_url
            .as_deref()
            .unwrap()
            .starts_with("data:image/jpeg;base64,"));

        // Evicted thumbnails (run-0..run-4) must be cleaned up on disk.
        assert!(!thumbs_dir.join("run-0_step1.jpg").exists());
        assert!(thumbs_dir.join("run-54_step1.jpg").exists());

        // History JSON on disk should not inline base64 blobs.
        let disk_json = fs::read_to_string(&history_path).unwrap();
        assert!(!disk_json.contains("data:image/jpeg;base64"));

        store.clear().unwrap();
        assert!(store.list().unwrap().is_empty());
        assert!(!thumbs_dir.join("run-54_step1.jpg").exists());

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn workflow_store_crud_persists() {
        let temp_dir = std::env::temp_dir().join(format!("airnxy-wf-{}", Uuid::new_v4()));
        let wf_path = temp_dir.join("workflows.json");
        let store = WorkflowStore::load_in(wf_path.clone());

        let saved = store
            .save(SavedWorkflow {
                id: String::new(),
                name: "Morning triage".to_string(),
                description: "Check inbox".to_string(),
                prompt: "Open browser and check mail".to_string(),
                mode: AgentMode::Guide,
                created_at_ms: 0,
                last_run_ms: None,
            })
            .unwrap();
        assert_eq!(saved.len(), 1);
        let id = saved[0].id.clone();

        let reloaded = WorkflowStore::load_in(wf_path);
        assert_eq!(reloaded.list().unwrap().len(), 1);

        let after_del = reloaded.delete(&id).unwrap();
        assert!(after_del.is_empty());

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
