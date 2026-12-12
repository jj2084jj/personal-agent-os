//! WebSocket gateway `Query` dispatch, provider probing, publish outbox, and artifact reads.

use super::auth::{Role, device_local_cli_control, device_office_access, kick_device_tokens};
use super::media_grant::request_media_upload_grant;
use super::{Ctx, Gateway};
use crate::engine::{OwnershipScope, is_forbidden_host_data_path};
use pao_protocol::*;
use std::collections::HashMap;

pub(super) async fn query_result(state: &Ctx, role: &Role, scope: &OwnershipScope, query: Query) -> QueryResult {
    let ctx = &state.gateway;
    let err = |m: String| QueryResult::Error { message: m };
    match query {
        // Handled per connection in `connection`.
        Query::WatchBrowser { .. } | Query::BrowserFrameAck => QueryResult::Done,
        Query::Devices => match crate::devices::list(&ctx.data_dir) {
            Ok(list) => QueryResult::Devices {
                devices: list
                    .into_iter()
                    .filter(|d| match scope {
                        OwnershipScope::Owner => true,
                        OwnershipScope::Device { device_id, .. } => &d.id == device_id,
                    })
                    .map(|d| DeviceInfo {
                        id: d.id,
                        name: d.name,
                        paired_at: d.paired_at,
                        office_access: d.office_access,
                        local_cli_control: d.local_cli_control,
                        account_access: d.account_access,
                    })
                    .collect(),
            },
            Err(e) => err(e),
        },
        Query::SetDeviceOfficeAccess { .. } if *role != Role::Owner => {
            err("only the Mac owner can update device AI Office permissions".into())
        }
        Query::SetDeviceOfficeAccess { id, access } => {
            let target_id = id.trim();
            match crate::devices::set_office_access(&ctx.data_dir, target_id, access) {
                Ok(_) => {
                    ctx.engine
                        .broadcast_live_event(EventBody::DeviceOfficeAccessChanged {
                            device_id: target_id.to_string(),
                            access,
                        })
                        .await;
                    QueryResult::Done
                }
                Err(e) => err(e),
            }
        }
        Query::SetDeviceLocalCliControl { .. } if *role != Role::Owner => {
            err("only the Mac owner can update device local CLI control permissions".into())
        }
        Query::SetDeviceLocalCliControl { id, enabled } => {
            let target_id = id.trim();
            match crate::devices::set_local_cli_control(&ctx.data_dir, target_id, enabled) {
                Ok(_) => {
                    ctx.engine
                        .broadcast_live_event(EventBody::DeviceLocalCliControlChanged {
                            device_id: target_id.to_string(),
                            enabled,
                        })
                        .await;
                    if !enabled {
                        let _ = ctx.engine.terminate_device_sessions(target_id, true).await;
                        kick_device_tokens(&state.device_sessions, target_id);
                        let _ = state.kicked_devices.send(target_id.to_string());
                    }
                    QueryResult::Done
                }
                Err(e) => err(e),
            }
        }
        Query::SetDeviceAccountAccess { .. } if *role != Role::Owner => {
            err("only the Mac owner can update device account access permissions".into())
        }
        Query::SetDeviceAccountAccess { id, enabled } => {
            let target_id = id.trim();
            match crate::devices::set_account_access(&ctx.data_dir, target_id, enabled) {
                Ok(_) => {
                    ctx.engine
                        .broadcast_live_event(EventBody::DeviceAccountAccessChanged {
                            device_id: target_id.to_string(),
                            enabled,
                        })
                        .await;
                    QueryResult::Done
                }
                Err(e) => err(e),
            }
        }
        Query::CreateInvite | Query::RevokeDevice { .. } if *role != Role::Owner => {
            err("only the Mac itself can pair or revoke devices".into())
        }
        Query::SaveAccount { .. }
        | Query::DeleteAccount { .. }
        | Query::SaveProviderApiKey { .. }
        | Query::InstallSkill { .. }
        | Query::SetSkillEnabled { .. }
        | Query::SaveMcpIntegration { .. }
        | Query::DeleteMcpIntegration { .. }
        | Query::TestMcpIntegration { .. }
        | Query::SaveHostPolicy { .. }
            if *role != Role::Owner =>
        {
            err("this action can only be done on the Mac itself".into())
        }
        Query::SaveAccount { account, username, password } => {
            let reg = pao_vault::Registry::new(&ctx.data_dir);
            let saved = reg.upsert(pao_vault::Account {
                id: account.id.clone(),
                service: account.service,
                alias: account.alias,
                purpose: account.purpose,
                allowed_origins: account.allowed_origins,
                username,
            });
            let stored = saved.and_then(|_| match password {
                Some(p) if !p.is_empty() => pao_vault::set_secret(&ctx.data_dir, &account.id, &p),
                _ => Ok(()),
            });
            match stored {
                Ok(()) => QueryResult::Done,
                Err(e) => err(e),
            }
        }
        Query::DeleteAccount { id } => match pao_vault::Registry::new(&ctx.data_dir).remove(&id) {
            Ok(()) => QueryResult::Done,
            Err(e) => err(e),
        },
        Query::SaveProviderApiKey { profile_id, api_key } => {
            let reg = crate::engine::load_provider_registry(&ctx.data_dir);
            let Some(profile) = reg.get(profile_id.trim()) else {
                return err(format!("unknown provider profile: `{profile_id}`"));
            };
            if profile.runtime != pao_agents::RuntimeKind::DirectApi {
                return err(format!("provider `{profile_id}` does not use a Direct API key"));
            }
            let Some(cred_ref) = profile.credential_ref.as_deref() else {
                return err(format!("provider `{profile_id}` has no credential slot"));
            };
            let account = cred_ref.strip_prefix("keychain:").unwrap_or(cred_ref);
            let trimmed = api_key.trim();
            let res = if trimmed.is_empty() {
                pao_vault::delete_secret(&ctx.data_dir, account)
            } else {
                pao_vault::set_secret(&ctx.data_dir, account, trimmed)
            };
            match res {
                Ok(()) => QueryResult::Done,
                Err(e) => err(e),
            }
        }
        Query::CreateInvite => {
            let Some(relay) = ctx.relay_url.clone() else {
                return err("no relay configured (start the host with PAO_RELAY_URL)".into());
            };
            let host = match crate::devices::host_keypair() {
                Ok(k) => k,
                Err(e) => return err(e),
            };
            match crate::devices::new_pairing_code(&ctx.data_dir) {
                Ok(code) => QueryResult::Invite {
                    json: serde_json::to_string(&pao_e2e::Invite {
                        room: pao_e2e::room_of(&host.public),
                        relay,
                        host_public: hex::encode(&host.public),
                        code,
                    })
                    .expect("serializable"),
                },
                Err(e) => err(e),
            }
        }
        Query::RevokeDevice { id } => match crate::devices::revoke(&ctx.data_dir, &id) {
            Ok(true) => {
                let target_id = id.trim();
                let _ = ctx.engine.terminate_device_sessions(target_id, false).await;
                kick_device_tokens(&state.device_sessions, target_id);
                let _ = state.kicked_devices.send(target_id.to_string());
                QueryResult::Done
            }
            Ok(false) => err("no such device".into()),
            Err(e) => err(e),
        },
        Query::Skills => match pao_skills::Registry::load(&ctx.data_dir) {
            Ok(r) => QueryResult::Skills { skills: crate::engine::skill_infos_from_registry(&r) },
            Err(e) => err(e),
        },
        Query::InstallSkill { path } => match pao_skills::install(&ctx.data_dir, &path) {
            Ok(_) => QueryResult::Done,
            Err(e) => err(e),
        },
        Query::SetSkillEnabled { id, enabled } => match pao_skills::set_enabled(&ctx.data_dir, &id, enabled) {
            Ok(()) => QueryResult::Done,
            Err(e) => err(e),
        },
        Query::Accounts => match pao_vault::Registry::new(&ctx.data_dir).list() {
            Ok(list) => {
                let grants: HashMap<String, Vec<String>> =
                    pao_vault::read_json_or_default(&ctx.data_dir.join("device_accounts.json")).unwrap_or_default();
                QueryResult::Accounts {
                    accounts: list
                        .iter()
                        .filter(|a| match scope {
                            OwnershipScope::Owner => true,
                            OwnershipScope::Device { device_id, author_id } => {
                                if crate::devices::account_access(&ctx.data_dir, device_id) {
                                    return true;
                                }
                                let by_author =
                                    grants.get(author_id).is_some_and(|ids| ids.iter().any(|id| id == &a.id));
                                let by_device =
                                    grants.get(device_id).is_some_and(|ids| ids.iter().any(|id| id == &a.id));
                                let prefixed = a.id.starts_with(&format!("{author_id}:"))
                                    || a.id.starts_with(&format!("{author_id}-"));
                                by_author || by_device || prefixed
                            }
                        })
                        .map(|a| AccountInfo {
                            id: a.id.clone(),
                            service: a.service.clone(),
                            alias: a.alias.clone(),
                            purpose: a.purpose.clone(),
                            allowed_origins: a.allowed_origins.clone(),
                        })
                        .collect(),
                }
            }
            Err(e) => err(e),
        },
        Query::ReadArtifact { session_id, path } => {
            if !ctx.engine.can_access(scope, session_id) {
                return err("unauthorized: session belongs to another principal".into());
            }
            match read_artifact(ctx, session_id, &path).await {
                Ok(artifact) => QueryResult::Artifact { artifact },
                Err(e) => err(e),
            }
        }
        Query::Stats => match ctx.engine.subscribe(0).await {
            Some(sub) => {
                let scoped: Vec<Event>;
                let events: &[Event] = match scope {
                    OwnershipScope::Owner => &sub.backlog,
                    OwnershipScope::Device { .. } => {
                        scoped =
                            sub.backlog.into_iter().filter(|e| ctx.engine.can_access(scope, e.session_id)).collect();
                        &scoped
                    }
                };
                let s = crate::stats::compute(events);
                QueryResult::Stats {
                    stats: StatsInfo {
                        tasks: s.tasks,
                        completed: s.completed,
                        failed: s.failed,
                        cancelled: s.cancelled,
                        interrupted: s.interrupted,
                        tool_calls: s.tool_calls,
                        approvals_asked: s.approvals_asked,
                        approvals_rejected: s.approvals_rejected,
                        policy_denials: s.policy_denials,
                        cost_usd: s.cost_usd,
                        mean_latency_ms: s.mean_latency_ms,
                    },
                }
            }
            None => err("engine stopped".into()),
        },
        Query::PromptFavorites => {
            let author_id = scope_author_id(scope);
            match ctx.engine.memory().list_prompt_favorites(author_id, None) {
                Ok(list) => QueryResult::PromptFavorites {
                    favorites: list
                        .into_iter()
                        .map(|rec| PromptFavoriteWire {
                            id: rec.id,
                            label: rec.label,
                            body: rec.body,
                            mode: rec.task_mode.as_str().to_string(),
                            pinned: rec.pinned,
                            shared: rec.scope == pao_memory::PromptScope::OwnerShared,
                        })
                        .collect(),
                },
                Err(e) => err(e.to_string()),
            }
        }
        Query::SavePromptFavorite { id, label, body, mode, pinned } => {
            let author_id = scope_author_id(scope);
            let is_owner = *role == Role::Owner;
            let record = pao_memory::PromptFavoriteRecord {
                id,
                author_id: Some(author_id.to_string()),
                scope: pao_memory::PromptScope::Personal,
                task_mode: pao_memory::SessionTaskMode::parse(&mode)
                    .unwrap_or(pao_memory::SessionTaskMode::GeneralChat),
                label,
                body,
                default_url: None,
                pinned,
                sort_order: 0,
            };
            match ctx.engine.memory().save_prompt_favorite(Some(author_id), is_owner, &record) {
                Ok(_) => QueryResult::Done,
                Err(e) => err(e.to_string()),
            }
        }
        Query::DeletePromptFavorite { id } => {
            let author_id = scope_author_id(scope);
            let is_owner = *role == Role::Owner;
            let db_path = ctx.data_dir.join("memory.db");
            match pao_memory::MemoryStore::open(&db_path)
                .and_then(|mut store| store.delete_prompt_favorite(Some(author_id), is_owner, &id))
            {
                Ok(()) => QueryResult::Done,
                Err(e) => err(e.to_string()),
            }
        }
        Query::Providers => query_providers(state, scope, false).await,
        Query::RefreshProviderQuotas => {
            if !matches!(scope, OwnershipScope::Owner) {
                err("only the Mac owner can refresh live provider quotas".to_string())
            } else {
                query_providers(state, scope, true).await
            }
        }
        Query::RoutingPreferences => {
            QueryResult::RoutingPreferences { preferences: crate::engine::load_routing_preferences(&ctx.data_dir) }
        }
        Query::UncertainPublishes => match list_uncertain_publishes(ctx, scope) {
            Ok(publishes) => QueryResult::UncertainPublishes { publishes },
            Err(e) => err(e),
        },
        Query::OfficeState => {
            if !device_office_access(&ctx.data_dir, role).can_read() {
                err("AI Office permission required".into())
            } else {
                match ctx.engine.office_snapshot().await {
                    Ok(snapshot) => QueryResult::OfficeState { snapshot },
                    Err(e) => err(e),
                }
            }
        }
        Query::CompressSessionForEmployee { session_id } => {
            if !device_office_access(&ctx.data_dir, role).can_manage() {
                err("AI Office manage permission required".into())
            } else {
                match ctx.engine.compress_session_for_employee(session_id, scope.clone()).await {
                    Ok(res) => res,
                    Err(e) => err(e),
                }
            }
        }
        Query::ListLocalWorkspaces => {
            if !device_local_cli_control(&ctx.data_dir, role) {
                err("local CLI control permission required".into())
            } else {
                let (recent, presets, home_dir) = ctx.engine.list_local_workspaces().await;
                QueryResult::LocalWorkspaces { recent, presets, home_dir }
            }
        }
        Query::MediaUploadGrant => request_media_upload_grant(ctx).await,
        Query::OfficeEmployeeEval { schedule_id } => {
            if !device_office_access(&ctx.data_dir, role).can_read() {
                err("AI Office permission required".into())
            } else {
                match pao_store::Store::open(&ctx.data_dir.join("events.db")) {
                    Ok(store) => match store.get_office_schedule(&schedule_id) {
                        Ok(Some(sched)) => {
                            let summary = store
                                .employee_eval_summary(&schedule_id, sched.kill_date, sched.target_success_rate_pct)
                                .unwrap_or_default();
                            let recent_runs = store.list_employee_runs(&schedule_id, 20).unwrap_or_default();
                            let proposals = store.list_employee_proposals(&schedule_id, 10).unwrap_or_default();
                            QueryResult::OfficeEmployeeEval { summary, recent_runs, proposals }
                        }
                        Ok(None) => err(format!("office schedule not found: {schedule_id}")),
                        Err(e) => err(e.to_string()),
                    },
                    Err(e) => err(e.to_string()),
                }
            }
        }
        Query::ListImpossibleEntries => {
            if !device_office_access(&ctx.data_dir, role).can_read() {
                err("AI Office permission required".into())
            } else {
                match pao_store::Store::open(&ctx.data_dir.join("events.db")) {
                    Ok(store) => match store.list_impossible_entries() {
                        Ok(entries) => QueryResult::ImpossibleEntries { entries },
                        Err(e) => err(e.to_string()),
                    },
                    Err(e) => err(e.to_string()),
                }
            }
        }
        Query::McpIntegrations => match pao_vault::McpRegistry::new(&ctx.data_dir).list_wire() {
            Ok(integrations) => QueryResult::McpIntegrations { integrations },
            Err(e) => err(e),
        },
        Query::SaveMcpIntegration { integration, secret } => {
            let reg = pao_vault::McpRegistry::new(&ctx.data_dir);
            let rec = pao_vault::McpIntegration {
                id: integration.id.clone(),
                preset: integration.preset,
                display_name: integration.display_name,
                url: integration.url,
                auth_kind: integration.auth_kind,
                auth_header: integration.auth_header,
                enabled: integration.enabled,
                write_policy: integration.write_policy,
                cached_tools: integration.cached_tools,
                last_checked_at: integration.last_checked_at,
                last_error: integration.last_error,
            };
            let saved = reg.upsert(rec);
            let stored = saved.and_then(|saved_item| match secret {
                Some(ref s) if s.trim().is_empty() => pao_vault::delete_mcp_secret(&ctx.data_dir, &saved_item.id),
                Some(ref s) => pao_vault::set_mcp_secret(&ctx.data_dir, &saved_item.id, s.trim()),
                None => Ok(()),
            });
            match stored {
                Ok(()) => QueryResult::Done,
                Err(e) => err(e),
            }
        }
        Query::DeleteMcpIntegration { id } => match pao_vault::McpRegistry::new(&ctx.data_dir).remove(id.trim()) {
            Ok(()) => QueryResult::Done,
            Err(e) => err(e),
        },
        Query::TestMcpIntegration { id } => {
            let reg = pao_vault::McpRegistry::new(&ctx.data_dir);
            let integration = match reg.get(id.trim()) {
                Ok(item) => item,
                Err(e) => return err(e),
            };
            let now = Utc::now();
            let probe = crate::mcp::external_mcp::probe_integration(&ctx.data_dir, &integration).await;
            let (tools_opt, err_opt) = match probe {
                Ok(tools) => (Some(tools), None),
                Err(e) => (None, Some(e)),
            };
            match reg.update_probe_result(&integration.id, tools_opt, err_opt, now) {
                Ok(updated) => {
                    let has_secret = pao_vault::get_mcp_secret(&ctx.data_dir, &updated.id).ok().flatten().is_some();
                    QueryResult::McpTestResult { integration: updated.into_wire(has_secret) }
                }
                Err(e) => err(e),
            }
        }
        Query::HostPolicy => QueryResult::HostPolicy { policy: crate::host_policy::load(&ctx.data_dir) },
        Query::SaveHostPolicy { policy } => match crate::host_policy::save(&ctx.data_dir, policy) {
            Ok(saved) => QueryResult::HostPolicy { policy: saved },
            Err(e) => err(e),
        },
    }
}

async fn query_providers(state: &Ctx, scope: &OwnershipScope, include_live_quota: bool) -> QueryResult {
    let ctx = &state.gateway;
    let reg = crate::engine::load_provider_registry(&ctx.data_dir);
    let profiles: Vec<pao_agents::ConnectionProfile> = reg.list().into_iter().cloned().collect();

    let mut probes = tokio::task::JoinSet::new();
    for profile in &profiles {
        let p = profile.clone();
        let data_dir = ctx.data_dir.clone();
        probes.spawn(async move {
            let mut res = pao_agents::probe::probe_provider(&p, include_live_quota).await;
            if p.runtime == pao_agents::RuntimeKind::DirectApi
                && !res.connected
                && data_dir.join("vault.enc").exists()
                && let Some(cred_ref) = p.credential_ref.as_deref()
            {
                let account = cred_ref.strip_prefix("keychain:").unwrap_or(cred_ref);
                if pao_vault::get_secret(&data_dir, account).is_ok_and(|v| !v.trim().is_empty()) {
                    res.connected = true;
                    res.reason = Some("Vault(Keychain) 설정됨".into());
                    if include_live_quota && res.quota.is_none() {
                        res.quota = Some(ProviderQuotaStatusWire {
                            supported: false,
                            summary: "종량제 API (PAO 누적 표시)".into(),
                            buckets: Vec::new(),
                            pao_input_tokens: 0,
                            pao_output_tokens: 0,
                            pao_cost_micros: 0,
                            note: Some("Direct API는 잔여 구독 쿼터 대신 PAO 누적 사용량을 표시합니다.".into()),
                        });
                    }
                }
            }
            (p.id, res)
        });
    }
    let mut probe_results: HashMap<String, pao_agents::ProviderProbeResult> = HashMap::new();
    while let Some(joined) = probes.join_next().await {
        if let Ok((id, res)) = joined {
            probe_results.insert(id, res);
        }
    }

    if include_live_quota {
        let mut cache = state.quota_cache.lock().unwrap_or_else(|e| e.into_inner());
        for (id, res) in &probe_results {
            if let Some(q) = &res.quota {
                cache.insert(id.clone(), q.clone());
            }
        }
    }
    let cached_quotas: HashMap<String, ProviderQuotaStatusWire> = if matches!(scope, OwnershipScope::Owner) {
        state.quota_cache.lock().unwrap_or_else(|e| e.into_inner()).clone()
    } else {
        HashMap::new()
    };

    let usage_by_profile = match ctx.engine.subscribe(0).await {
        Some(sub) => {
            let scoped: Vec<Event>;
            let events: &[Event] = match scope {
                OwnershipScope::Owner => &sub.backlog,
                OwnershipScope::Device { .. } => {
                    scoped = sub.backlog.into_iter().filter(|e| ctx.engine.can_access(scope, e.session_id)).collect();
                    &scoped
                }
            };
            crate::stats::compute_provider_usage(events)
        }
        None => HashMap::new(),
    };

    let req = pao_agents::providers::ProviderSelectionRequest {
        role_id: "default".into(),
        allows_side_effects: false,
        requires_tools: false,
        requires_vision: false,
        requires_structured_output: false,
        requires_strict_hard_cap: false,
        data_egress_policy: pao_agents::providers::DataEgressPolicy::AnyCloud,
        approved_providers: None,
        preferred_profile_id: None,
        requested_model: None,
        estimated_tokens: 0,
        estimated_usd: 0.0,
        author_quota: None,
    };

    let providers = profiles
        .iter()
        .map(|profile| {
            let (gate_ready, gate_reason) = match profile.check_eligibility(&req) {
                Ok(_) => (true, None),
                Err(reason) => (false, Some(format!("{reason:?}"))),
            };
            let egress = match profile.data_egress {
                pao_agents::providers::DataEgressPolicy::LocalOnly => "local_only",
                pao_agents::providers::DataEgressPolicy::ApprovedCloud => "approved_cloud",
                pao_agents::providers::DataEgressPolicy::AnyCloud => "any_cloud",
            };
            let models = profile
                .models
                .iter()
                .map(|m| {
                    let (verification, failure_reason) = match &m.verification {
                        pao_agents::ModelVerificationState::Candidate => ("candidate".to_string(), None),
                        pao_agents::ModelVerificationState::Verified => ("verified".to_string(), None),
                        pao_agents::ModelVerificationState::Failed { reason } => {
                            ("failed".to_string(), Some(reason.clone()))
                        }
                    };
                    ProviderModelWire {
                        model_id: m.model_id.clone(),
                        label: m.model_id.clone(),
                        verification,
                        failure_reason,
                    }
                })
                .collect();

            let probe = probe_results.get(&profile.id);
            let connected = probe.is_some_and(|p| p.connected);
            let connection_reason = probe.and_then(|p| p.reason.clone());
            let usage = usage_by_profile.get(&profile.id).copied();
            let base_quota = probe.and_then(|p| p.quota.clone()).or_else(|| cached_quotas.get(&profile.id).cloned());
            let quota = match (base_quota, usage) {
                (Some(mut q), Some(u)) => {
                    q.pao_input_tokens = u.input_tokens;
                    q.pao_output_tokens = u.output_tokens;
                    q.pao_cost_micros = u.cost_micros;
                    Some(q)
                }
                (Some(q), None) => Some(q),
                (None, Some(u)) if u.input_tokens > 0 || u.output_tokens > 0 || u.cost_micros > 0 => {
                    Some(ProviderQuotaStatusWire {
                        supported: false,
                        summary: "PAO 누적 사용량".into(),
                        buckets: Vec::new(),
                        pao_input_tokens: u.input_tokens,
                        pao_output_tokens: u.output_tokens,
                        pao_cost_micros: u.cost_micros,
                        note: Some("PAO에서 기록된 누적 사용량입니다.".into()),
                    })
                }
                (None, _) => None,
            };

            ProviderStatusWire {
                id: profile.id.clone(),
                provider: profile.provider.as_str().to_string(),
                runtime: profile.runtime.as_str().to_string(),
                billing: profile.billing_mode.ledger_cost_label().to_string(),
                egress: egress.to_string(),
                gate_ready,
                gate_reason,
                display_name: profile.display_name.clone(),
                default_model: profile.default_model.clone(),
                models,
                connected,
                connection_reason,
                quota,
            }
        })
        .collect();
    QueryResult::Providers { providers }
}

fn scope_author_id(scope: &OwnershipScope) -> &str {
    match scope {
        OwnershipScope::Owner => "owner",
        OwnershipScope::Device { device_id, author_id } => {
            let trimmed = author_id.trim();
            if trimmed.is_empty() { device_id.as_str() } else { trimmed }
        }
    }
}

fn list_uncertain_publishes(ctx: &Gateway, scope: &OwnershipScope) -> Result<Vec<UncertainPublishWire>, String> {
    let events_db = ctx.data_dir.join("events.db");
    if !events_db.is_file() {
        return Ok(Vec::new());
    }
    let store = pao_store::Store::open(&events_db).map_err(|e| e.to_string())?;
    let accounts = pao_vault::Registry::new(&ctx.data_dir).list().unwrap_or_default();
    let caller_author = scope_author_id(scope);
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for account in accounts {
        let lower_service = account.service.to_ascii_lowercase();
        let candidates = [account.service.as_str(), lower_service.as_str()];
        for channel in candidates {
            if let Some(rec) =
                store.active_publish_intent_for_target(channel, &account.alias).map_err(|e| e.to_string())?
                && rec.state == pao_store::PublishIntentState::Uncertain
            {
                let allowed = match scope {
                    OwnershipScope::Owner => true,
                    OwnershipScope::Device { .. } => rec.author_id == caller_author,
                };
                if allowed && seen.insert(rec.publish_intent_id.clone()) {
                    out.push(UncertainPublishWire {
                        id: rec.publish_intent_id,
                        channel: rec.channel,
                        account_alias: rec.account_alias,
                        revision_hash: rec.content_sha256,
                    });
                }
            }
        }
    }
    Ok(out)
}

const TEXT_LIMIT: usize = 256 * 1024;
const IMAGE_LIMIT: u64 = 700 * 1024;

/// Reads a file only if it resolves (symlinks included) inside the session's
/// workspace and outside the host data dir.
async fn read_artifact(
    ctx: &Gateway,
    session_id: SessionId,
    path: &std::path::Path,
) -> Result<ArtifactContent, String> {
    let backlog = ctx.engine.subscribe(0).await.ok_or("engine stopped")?.backlog;
    let workspace = backlog
        .iter()
        .find_map(|e| match &e.body {
            EventBody::SessionCreated { workspace, .. } if e.session_id == session_id => Some(workspace.clone()),
            _ => None,
        })
        .ok_or("unknown session")?;
    let full = if path.is_absolute() { path.to_path_buf() } else { workspace.join(path) };
    let real = full.canonicalize().map_err(|e| format!("{}: {e}", full.display()))?;
    if !real.starts_with(&workspace) || is_forbidden_host_data_path(&real, &ctx.data_dir) {
        return Err("only files inside the session's workspace can be viewed".into());
    }
    let meta = std::fs::metadata(&real).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    let ext = real.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let is_image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp");
    let mut out =
        ArtifactContent { path: real.clone(), size: meta.len(), text: None, image_base64: None, truncated: false };
    if is_image {
        if meta.len() > IMAGE_LIMIT {
            out.truncated = true;
        } else {
            use base64::Engine as _;
            let bytes = std::fs::read(&real).map_err(|e| e.to_string())?;
            out.image_base64 = Some(base64::engine::general_purpose::STANDARD.encode(bytes));
        }
        return Ok(out);
    }
    let bytes = std::fs::read(&real).map_err(|e| e.to_string())?;
    let shown = &bytes[..bytes.len().min(TEXT_LIMIT)];
    match std::str::from_utf8(shown) {
        Ok(t) => out.text = Some(t.to_string()),
        // Cut in the middle of a character: keep the valid prefix.
        Err(e) if e.error_len().is_none() => out.text = Some(String::from_utf8_lossy(&shown[..e.valid_up_to()]).into()),
        Err(_) => return Err("binary file (not shown)".into()),
    }
    out.truncated = bytes.len() > TEXT_LIMIT;
    Ok(out)
}
