//! Alan's account-specific llmfs generation protocol. No default role, pool,
//! agent history, shell, or tool loop participates in either round.
use super::*;
use crate::alan_client::{
    AlanRuntime, M3_MOUNT_PATH, MountAccess, TempDefinitionDir, build_m3_runtime_config,
};
use alan_ap::{Fid, OpenMode};
use alan_app_sdk::ApClient;
use rust_decimal::Decimal;
use serde_json::Value;
use std::time::Duration;

pub(super) struct AlanHost;

impl Transport for AlanHost {
    async fn generate(
        &mut self,
        turn: Turn<'_>,
        dispatched: &mut bool,
    ) -> Result<Reply, CompanionRunStatus> {
        let dir = TempDefinitionDir::create("companion", SYSTEM).map_err(|_| HostUnavailable)?;
        let config = build_m3_runtime_config(Some(dir.path().into()), true)
            .with_cwd(dir.path())
            .with_state_dir(dir.path().join("state"));
        let runtime = AlanRuntime::spawn_with_server(
            config,
            M3_MOUNT_PATH,
            turn.mount,
            MountAccess::ReadOnly,
        )
        .await
        .map_err(|_| HostUnavailable)?;
        let result = tokio::time::timeout(
            Duration::from_secs(120),
            generate(
                runtime.ap(),
                turn.profile,
                turn.model,
                &turn.payload,
                dispatched,
            ),
        )
        .await;
        let _ = runtime.shutdown().await;
        result.unwrap_or(Err(TimedOut))
    }
}

fn check_quota(doc: &Value, profile: &str) -> Result<(), CompanionRunStatus> {
    let snapshot = &doc["quota"];
    if doc["account"] != profile || doc["version"] != 1 || snapshot["availability"] != "reported" {
        return Err(BlockedQuotaUnknown);
    }
    let amount = |v: &Value| v.as_number()?.to_string().parse::<Decimal>().ok();
    let mut available = false;
    if let Some(balance) = amount(&snapshot["balance"]["amount"]) {
        if balance <= Decimal::ZERO {
            return Err(BlockedQuotaExhausted);
        }
        available = true;
    }
    for window in snapshot["windows"].as_array().ok_or(BlockedQuotaUnknown)? {
        let remaining = amount(&window["remaining"])
            .or_else(|| amount(&window["limit"])?.checked_sub(amount(&window["used"])?))
            .ok_or(BlockedQuotaUnknown)?;
        if remaining <= Decimal::ZERO {
            return Err(BlockedQuotaExhausted);
        }
        available = true;
    }
    available.then_some(()).ok_or(BlockedQuotaUnknown)
}

async fn generate(
    ap: &ApClient,
    profile: &str,
    model: &str,
    payload: &[u8],
    dispatched: &mut bool,
) -> Result<Reply, CompanionRunStatus> {
    let account = format!("/mnt/llm/accounts/{profile}");
    let quota: Value = serde_json::from_slice(
        &ap.read_file(&format!("{account}/quota"))
            .await
            .map_err(|_| HostUnavailable)?,
    )
    .map_err(|_| BlockedQuotaUnknown)?;
    check_quota(&quota, profile)?;
    let slug = model.replace('%', "%25").replace('/', "%2F");
    let base = format!("{account}/call/{slug}");
    let server = ap.server();
    // Clone requires a read-write open. Reading it yields an isolated g<number>.
    let fid = Fid::fresh();
    let parts = format!("{base}/clone")
        .split('/')
        .skip(1)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    server
        .walk(Fid::ROOT, fid, &parts)
        .await
        .map_err(|_| HostUnavailable)?;
    server
        .open(fid, OpenMode::ReadWrite)
        .await
        .map_err(|_| HostUnavailable)?;
    let bytes = server.read(fid, 0, 64).await.map_err(|_| HostUnavailable)?;
    server.clunk(fid).await.map_err(|_| HostUnavailable)?;
    let id = std::str::from_utf8(&bytes).map_err(|_| HostUnavailable)?;
    if !id
        .strip_prefix('g')
        .is_some_and(|s| s.parse::<u64>().is_ok())
    {
        return Err(HostUnavailable);
    }
    let generation = format!("{base}/{id}");
    let mut events = ap
        .tail(&format!("{generation}/events"))
        .await
        .map_err(|_| HostUnavailable)?;
    *dispatched = true;
    ap.write_file(&format!("{generation}/data"), payload)
        .await
        .map_err(|_| HostUnavailable)?;
    let raw = read_reply(&mut events).await?;
    let status: Value = serde_json::from_slice(
        &ap.read_file(&format!("{generation}/status"))
            .await
            .map_err(|_| HostUnavailable)?,
    )
    .map_err(|_| PartialFailure)?;
    if status["generation"] != id
        || status["status"] != "done"
        || status["provenance"]["actual_account"] != profile
        || status["provenance"]["actual_model"] != model
    {
        return Err(PartialFailure);
    }
    let tokens = &status["tokens"];
    let usage = tokens["prompt_tokens"]
        .as_u64()
        .zip(tokens["completion_tokens"].as_u64())
        .filter(|_| tokens["available"] == true);
    Ok(Reply { raw, usage })
}

async fn read_reply(events: &mut alan_app_sdk::ApTail) -> Result<String, CompanionRunStatus> {
    let mut buffer = Vec::new();
    let mut raw = String::new();
    loop {
        let chunk = events.read(65536).await.map_err(|_| HostUnavailable)?;
        if chunk.is_empty() || events.offset() > 8 * 1024 * 1024 {
            return Err(PartialFailure);
        }
        buffer.extend(chunk);
        while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
            let event: Value =
                serde_json::from_slice(&buffer[..end]).map_err(|_| PartialFailure)?;
            buffer.drain(..=end);
            if event["version"] != 1
                || ["error", "aborted", "rejected", "tool_call"]
                    .iter()
                    .any(|k| event.get(k).is_some())
                || !matches!(
                    event["finish_reason"].as_str(),
                    None | Some("stop" | "STOP" | "completed" | "end_turn" | "stop_sequence")
                )
            {
                return Err(PartialFailure);
            }
            if let Some(text) = event["text"].as_str() {
                raw.push_str(text);
            }
            if event["done"] == true {
                return Ok(raw);
            }
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn account_wire_rejects_exhaustion_partial_stream_and_wrong_provenance() -> Result<()> {
    use alan_ap::FileKind;
    let fs = Arc::new(MemFs::writable());
    let ap = ApClient::new(fs.clone());
    let mut parent = Fid::ROOT;
    for name in ["mnt", "llm", "accounts", "chosen", "call", "reader", "g0"] {
        let fid = Fid::fresh();
        fs.create(parent, fid, name, FileKind::Dir)
            .await
            .map_err(|_| anyhow::anyhow!("create {name}"))?;
        parent = fid;
    }
    let base = "/mnt/llm/accounts/chosen";
    let quota = format!("{base}/quota");
    let path = format!("{base}/call/reader/g0");
    let data = format!("{path}/data");
    let events = format!("{path}/events");
    let status = format!("{path}/status");
    ap.create_and_write(&quota, br#"{"account":"chosen","version":1,"quota":{"availability":"reported","windows":[{"remaining":0}]}}"#).await?;
    ap.create_and_write(&format!("{base}/call/reader/clone"), b"g0")
        .await?;
    ap.create_and_write(&data, b"").await?;
    let mut sent = false;
    assert_eq!(
        check_quota(
            &json!({"version":1,"account":"chosen","quota":{"availability":"unknown"}}),
            "chosen"
        ),
        Err(BlockedQuotaUnknown)
    );
    assert_eq!(
        generate(&ap, "chosen", "reader", b"request", &mut sent)
            .await
            .err(),
        Some(BlockedQuotaExhausted)
    );
    assert!(!sent);
    ap.write_file(&quota, br#"{"account":"chosen","version":1,"quota":{"availability":"reported","windows":[{"remaining":2}]}}"#).await?;
    ap.create_and_write(&events, b"{\"version\":1,\"text\":\"abc\"}\n")
        .await?;
    assert_eq!(
        generate(&ap, "chosen", "reader", b"request", &mut sent)
            .await
            .err(),
        Some(PartialFailure)
    );
    assert!(sent);
    assert_eq!(ap.read_file(&data).await?, b"request");
    ap.write_file(
        &events,
        b"{\"version\":1,\"text\":\"abc\"}\n{\"version\":1,\"done\":true}\n",
    )
    .await?;
    let mut doc = json!({"status":"done","generation":"g0","provenance":{"actual_account":"other","actual_model":"reader"},
        "tokens":{"available":true,"prompt_tokens":50,"completion_tokens":12}});
    ap.create_and_write(&status, &serde_json::to_vec(&doc)?)
        .await?;
    assert_eq!(
        generate(&ap, "chosen", "reader", b"request", &mut sent)
            .await
            .err(),
        Some(PartialFailure)
    );
    doc["provenance"]["actual_account"] = json!("chosen");
    ap.write_file(&status, &serde_json::to_vec(&doc)?).await?;
    let reply = generate(&ap, "chosen", "reader", b"request", &mut sent)
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    assert_eq!(reply.raw, "abc");
    assert_eq!(reply.usage, Some((50, 12)));
    Ok(())
}
