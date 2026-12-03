//! Host bridge for `pao-memory` (`POL-DATA-01`..`POL-DATA-04`, `POL-UI-03`).
//!
//! Opens `<data_dir>/memory.db` and exposes fail-closed author-scoped retrieval,
//! prompt favorite management, and atomic consent revocation.

use pao_memory::{
    BoundedContext, DEFAULT_MEMORY_TOKEN_CAP, MemoryEntry, MemoryError, MemoryLayer, MemoryStore, NewMemoryEntry,
    PromptFavoriteRecord, Result, RevocationSummary, SessionTaskMode, now_ms,
};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

/// Thread-safe Host handle to `pao_memory::MemoryStore`.
#[derive(Clone)]
pub struct HostMemory {
    store: Arc<Mutex<MemoryStore>>,
}

impl HostMemory {
    /// Opens `<data_dir>/memory.db`.
    pub fn open_in_data_dir(data_dir: &Path) -> Result<Self> {
        Self::open(&data_dir.join("memory.db"))
    }

    /// Opens a `MemoryStore` at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self { store: Arc::new(Mutex::new(MemoryStore::open(path)?)) })
    }

    /// Opens an in-memory `MemoryStore` (used when `data_dir` is not backed by disk).
    pub fn in_memory() -> Result<Self> {
        Ok(Self { store: Arc::new(Mutex::new(MemoryStore::in_memory()?)) })
    }

    fn lock(&self) -> MutexGuard<'_, MemoryStore> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Inserts or refreshes a memory entry through `MemoryStore`, enforcing author scope and tombstones.
    pub fn upsert_entry(&self, entry: NewMemoryEntry) -> Result<MemoryEntry> {
        self.lock().upsert_entry(entry)
    }

    /// Retrieves bounded FTS5 context for `author_id`, strictly capped at `DEFAULT_MEMORY_TOKEN_CAP` (`2_000`).
    ///
    /// Fails closed if `author_id` is empty or if any returned author-owned entry does not match `author_id`.
    pub fn bounded_context_for_author(
        &self,
        author_id: &str,
        query: &str,
        token_cap: Option<usize>,
    ) -> Result<BoundedContext> {
        let trimmed_author = require_non_empty_author(author_id, "bounded_context_for_author")?;
        let effective_cap = token_cap.unwrap_or(DEFAULT_MEMORY_TOKEN_CAP).min(DEFAULT_MEMORY_TOKEN_CAP);
        let ctx = self.lock().retrieve_context(trimmed_author, query, effective_cap, now_ms())?;
        verify_context_author_scope(&ctx, trimmed_author)?;
        Ok(ctx)
    }

    /// Layer-restricted variant of `bounded_context_for_author` (e.g., `WRITER_ALLOWED_MEMORY_LAYERS`).
    pub fn bounded_context_for_layers(
        &self,
        author_id: &str,
        allowed_layers: &[MemoryLayer],
        query: &str,
        token_cap: Option<usize>,
    ) -> Result<BoundedContext> {
        let trimmed_author = require_non_empty_author(author_id, "bounded_context_for_layers")?;
        let effective_cap = token_cap.unwrap_or(DEFAULT_MEMORY_TOKEN_CAP).min(DEFAULT_MEMORY_TOKEN_CAP);
        let ctx = self.lock().retrieve_context_scoped(
            Some(trimmed_author),
            allowed_layers,
            query,
            effective_cap,
            now_ms(),
        )?;
        verify_context_author_scope(&ctx, trimmed_author)?;
        Ok(ctx)
    }

    /// Saves a `PromptFavoriteRecord`, enforcing secret rejection, `author_id` isolation, and Owner checks.
    pub fn save_prompt_favorite(
        &self,
        actor_author_id: Option<&str>,
        is_owner: bool,
        record: &PromptFavoriteRecord,
    ) -> Result<PromptFavoriteRecord> {
        self.lock().save_prompt_favorite(actor_author_id, is_owner, record)
    }

    /// Lists `author_id`'s `Personal` prompt favorites and read-only `OwnerShared` templates.
    pub fn list_prompt_favorites(
        &self,
        author_id: &str,
        task_mode: Option<SessionTaskMode>,
    ) -> Result<Vec<PromptFavoriteRecord>> {
        let trimmed_author = require_non_empty_author(author_id, "list_prompt_favorites")?;
        self.lock().list_prompt_favorites(trimmed_author, task_mode)
    }

    /// Atomically purges derived entries for `(author_id, source_ids)` and records permanent tombstones (`POL-DATA-03`).
    pub fn revoke_author_consent(&self, author_id: &str, source_ids: &[String]) -> Result<RevocationSummary> {
        let trimmed_author = require_non_empty_author(author_id, "revoke_author_consent")?;
        self.lock().revoke_author_consent(trimmed_author, source_ids, false, now_ms())
    }

    /// Atomically purges all memory, rubrics, personal favorites, and preferences for `author_id` with tombstones.
    pub fn revoke_all_author_consent(&self, author_id: &str) -> Result<RevocationSummary> {
        let trimmed_author = require_non_empty_author(author_id, "revoke_all_author_consent")?;
        self.lock().revoke_author_consent(trimmed_author, &[], true, now_ms())
    }
}

fn require_non_empty_author<'a>(author_id: &'a str, op: &str) -> Result<&'a str> {
    let trimmed = author_id.trim();
    if trimmed.is_empty() {
        return Err(MemoryError::AuthorScopeViolation(format!("`{op}` requires a non-empty author_id")));
    }
    Ok(trimmed)
}

fn verify_context_author_scope(ctx: &BoundedContext, expected_author: &str) -> Result<()> {
    for entry in &ctx.entries {
        if let Some(owner) = entry.author_id.as_deref()
            && owner != expected_author
        {
            return Err(MemoryError::AuthorScopeViolation(format!(
                "retrieved memory entry `{}` belongs to mismatched author `{owner}`",
                entry.entry_id
            )));
        }
    }
    Ok(())
}
