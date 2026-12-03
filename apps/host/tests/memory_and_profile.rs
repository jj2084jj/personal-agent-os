//! Integration tests for Host `pao-memory` integration (`POL-DATA-01`..`POL-DATA-04`, `POL-UI-03`)
//! and per-(author_id, account_alias) Ego profile isolation (`POL-DATA-05`).

mod common;

use common::{boot, tmp};
use pao_browser::{ProfileIsolationError, ProfileScope, resolve_isolated_profile_dir, validate_active_profile_binding};
use pao_memory::{
    DEFAULT_MEMORY_TOKEN_CAP, MemoryError, MemoryLayer, NewMemoryEntry, PromptFavoriteRecord, PromptScope,
    SessionTaskMode,
};
use std::path::Path;

fn author_entry(author_id: &str, source_doc_id: Option<&str>, title: &str, body: &str) -> NewMemoryEntry {
    NewMemoryEntry {
        entry_id: None,
        layer: MemoryLayer::AuthorProfile,
        author_id: Some(author_id.into()),
        source_doc_id: source_doc_id.map(str::to_string),
        origin: None,
        title: title.into(),
        body: body.into(),
        expires_at_ms: None,
        now_ms: None,
    }
}

fn personal_favorite(id: &str, author_id: &str, label: &str, body: &str) -> PromptFavoriteRecord {
    PromptFavoriteRecord {
        id: id.into(),
        author_id: Some(author_id.into()),
        scope: PromptScope::Personal,
        task_mode: SessionTaskMode::BlogPost,
        label: label.into(),
        body: body.into(),
        default_url: Some("https://blog.naver.com".into()),
        pinned: true,
        sort_order: 1,
    }
}

#[tokio::test]
async fn host_memory_isolates_authors_and_enforces_token_cap_and_secret_guard() {
    let dir = tmp("pao-host-memory");
    let h = boot(dir.clone(), 60_000).await;
    assert!(dir.join("data/memory.db").exists(), "Engine::spawn must initialize <data_dir>/memory.db");

    let mem = h.engine.memory();

    mem.upsert_entry(author_entry(
        "author-a",
        Some("doc-a1"),
        "Author A Style",
        "Keep paragraphs short and use polite Korean endings for technical reviews.",
    ))
    .unwrap();
    mem.upsert_entry(author_entry(
        "author-b",
        Some("doc-b1"),
        "Author B Style",
        "Use storytelling intros and conversational tone for travel diaries.",
    ))
    .unwrap();

    // Author A only sees Author A's memory entries, never Author B's.
    let ctx_a = mem.bounded_context_for_author("author-a", "style", None).unwrap();
    assert_eq!(ctx_a.token_cap, DEFAULT_MEMORY_TOKEN_CAP);
    assert_eq!(ctx_a.entries.len(), 1);
    assert_eq!(ctx_a.entries[0].author_id.as_deref(), Some("author-a"));
    assert!(ctx_a.entries[0].body.contains("polite Korean"));

    // Author B only sees Author B's memory entries, never Author A's.
    let ctx_b = mem.bounded_context_for_author("author-b", "style", None).unwrap();
    assert_eq!(ctx_b.entries.len(), 1);
    assert_eq!(ctx_b.entries[0].author_id.as_deref(), Some("author-b"));
    assert!(ctx_b.entries[0].body.contains("travel diaries"));

    // Fail-closed on empty author_id.
    assert!(matches!(mem.bounded_context_for_author("   ", "style", None), Err(MemoryError::AuthorScopeViolation(_))));

    // Token cap is clamped at DEFAULT_MEMORY_TOKEN_CAP (2_000) and enforced for smaller caps.
    let clamped = mem.bounded_context_for_author("author-a", "style", Some(DEFAULT_MEMORY_TOKEN_CAP + 5_000)).unwrap();
    assert_eq!(clamped.token_cap, DEFAULT_MEMORY_TOKEN_CAP);

    let tiny_cap = mem.bounded_context_for_author("author-a", "style", Some(5)).unwrap();
    assert!(tiny_cap.total_tokens <= 5);
    assert_eq!(tiny_cap.entries.len(), 0);
    assert_eq!(tiny_cap.truncated_count, 1);

    // Prompt favorites isolate Personal items across authors and block embedded secrets.
    let fav_a = personal_favorite("fav-a", "author-a", "Tech Review", "Write a concise hardware review.");
    let fav_b = personal_favorite("fav-b", "author-b", "Travel Log", "Summarize today's itinerary.");
    let shared = PromptFavoriteRecord {
        id: "fav-shared".into(),
        author_id: None,
        scope: PromptScope::OwnerShared,
        task_mode: SessionTaskMode::BlogPost,
        label: "Shared Template".into(),
        body: "Start with a clear summary.".into(),
        default_url: None,
        pinned: false,
        sort_order: 10,
    };

    mem.save_prompt_favorite(Some("author-a"), false, &fav_a).unwrap();
    mem.save_prompt_favorite(Some("author-b"), false, &fav_b).unwrap();
    mem.save_prompt_favorite(None, true, &shared).unwrap();

    // Cross-author Personal write fails closed.
    assert!(matches!(
        mem.save_prompt_favorite(Some("author-b"), false, &fav_a),
        Err(MemoryError::AuthorScopeViolation(_))
    ));

    // Secret in prompt favorite body fails closed.
    let leaked = personal_favorite("fav-leak", "author-a", "Bad", "Use sk-ant-secret12345 to authenticate");
    assert!(matches!(
        mem.save_prompt_favorite(Some("author-a"), false, &leaked),
        Err(MemoryError::SecretInPromptForbidden(_))
    ));

    let list_a = mem.list_prompt_favorites("author-a", Some(SessionTaskMode::BlogPost)).unwrap();
    let ids_a: Vec<&str> = list_a.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids_a, vec!["fav-a", "fav-shared"]);

    let list_b = mem.list_prompt_favorites("author-b", Some(SessionTaskMode::BlogPost)).unwrap();
    let ids_b: Vec<&str> = list_b.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids_b, vec!["fav-b", "fav-shared"]);

    h.engine.shutdown();
}

#[tokio::test]
async fn host_memory_consent_revocation_deletes_entries_and_blocks_reinsertion() {
    let dir = tmp("pao-host-revoke");
    let h = boot(dir, 60_000).await;
    let mem = h.engine.memory();

    mem.upsert_entry(author_entry(
        "author-a",
        Some("doc-revoked"),
        "Revoked Draft Style",
        "Unique phrase zephyrrevoked from consented essay.",
    ))
    .unwrap();
    mem.upsert_entry(author_entry(
        "author-a",
        Some("doc-kept"),
        "Kept Draft Style",
        "Unique phrase quasarkept from another essay.",
    ))
    .unwrap();
    mem.upsert_entry(author_entry(
        "author-b",
        Some("doc-revoked"),
        "Other Author Style",
        "Unique phrase betashared sharing the same doc id.",
    ))
    .unwrap();

    let summary = mem.revoke_author_consent("author-a", &["doc-revoked".into()]).unwrap();
    assert_eq!(summary.author_id, "author-a");
    assert_eq!(summary.deleted_memory_entries, 1);
    assert!(summary.tombstones_recorded >= 1);

    // Revoked entry is gone for author-a, while doc-kept and author-b remain intact.
    let ctx_a_revoked = mem.bounded_context_for_author("author-a", "zephyrrevoked", None).unwrap();
    assert!(ctx_a_revoked.entries.is_empty());

    let ctx_a_kept = mem.bounded_context_for_author("author-a", "quasarkept", None).unwrap();
    assert_eq!(ctx_a_kept.entries.len(), 1);
    assert_eq!(ctx_a_kept.entries[0].source_doc_id.as_deref(), Some("doc-kept"));

    let ctx_b = mem.bounded_context_for_author("author-b", "betashared", None).unwrap();
    assert_eq!(ctx_b.entries.len(), 1);

    // Reinsertion with revoked source_doc_id is blocked by tombstone.
    let reinsert_by_doc = mem.upsert_entry(author_entry(
        "author-a",
        Some("doc-revoked"),
        "New Title",
        "Brand new body linked to revoked doc.",
    ));
    assert!(matches!(reinsert_by_doc, Err(MemoryError::RevokedByTombstone(_))));

    // Reinsertion with identical content hash (even without source_doc_id) is also blocked.
    let reinsert_by_hash = mem.upsert_entry(author_entry(
        "author-a",
        None,
        "Revoked Draft Style",
        "Unique phrase zephyrrevoked from consented essay.",
    ));
    assert!(matches!(reinsert_by_hash, Err(MemoryError::RevokedByTombstone(_))));

    h.engine.shutdown();
}

#[test]
fn ego_profile_dir_isolates_author_account_and_test_prod_scopes() {
    let base = Path::new("/var/lib/pao-data");

    let a_naver_prod =
        ProfileScope { author_id: "author-a".into(), account_alias: "naver-main".into(), is_test_profile: false };
    let b_naver_prod =
        ProfileScope { author_id: "author-b".into(), account_alias: "naver-main".into(), is_test_profile: false };
    let a_tistory_prod =
        ProfileScope { author_id: "author-a".into(), account_alias: "tistory-main".into(), is_test_profile: false };
    let a_naver_test =
        ProfileScope { author_id: "author-a".into(), account_alias: "naver-main".into(), is_test_profile: true };

    let p_a_naver = resolve_isolated_profile_dir(base, &a_naver_prod).unwrap();
    let p_b_naver = resolve_isolated_profile_dir(base, &b_naver_prod).unwrap();
    let p_a_tistory = resolve_isolated_profile_dir(base, &a_tistory_prod).unwrap();
    let p_a_test = resolve_isolated_profile_dir(base, &a_naver_test).unwrap();

    assert_eq!(p_a_naver, base.join("ego-profiles/prod/author-a/naver-main"));
    assert_eq!(p_b_naver, base.join("ego-profiles/prod/author-b/naver-main"));
    assert_eq!(p_a_tistory, base.join("ego-profiles/prod/author-a/tistory-main"));
    assert_eq!(p_a_test, base.join("ego-profiles/test/author-a/naver-main"));

    assert_ne!(p_a_naver, p_b_naver);
    assert_ne!(p_a_naver, p_a_tistory);
    assert_ne!(p_a_naver, p_a_test);

    // Unsafe or empty identifiers fail closed without falling back to a default profile.
    for bad in ["", "..", "../other", "a/b", "author a", "a\0b"] {
        let scope = ProfileScope { author_id: bad.into(), account_alias: "naver-main".into(), is_test_profile: false };
        assert!(resolve_isolated_profile_dir(base, &scope).is_err());
    }

    assert!(validate_active_profile_binding(&a_naver_prod, &a_naver_prod).is_ok());
    assert!(matches!(
        validate_active_profile_binding(&a_naver_prod, &b_naver_prod),
        Err(ProfileIsolationError::ProfileBindingMismatch { .. })
    ));
    assert!(matches!(
        validate_active_profile_binding(&a_naver_prod, &a_naver_test),
        Err(ProfileIsolationError::ProfileBindingMismatch { .. })
    ));
}
