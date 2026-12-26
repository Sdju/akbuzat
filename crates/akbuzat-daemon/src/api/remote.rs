//! Grant directory watcher and remote Noise KK RPC session server.

use crate::api::{Api, Caller, Principal};
use akbuzat_core::{
    crypto::token,
    id::valid_id,
    peer::Grant,
    permissions::{remote_event_subscribe_scope, OPERATOR_SOURCE},
    rpc::{event_notification, find_method, response_envelope, PERMISSION_DENIED},
    Result,
};
use akbuzat_tunnel::{Channel, GrantStore};
use serde_json::json;
use std::{collections::HashMap, fs, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    task::{JoinHandle, JoinSet},
    time::{sleep, timeout},
};

// Changes fail closed, including unreadable or malformed grants. Dropping a
// connector's JoinSet also closes its subscriptions and pending handshakes.
pub(crate) async fn watch(store: GrantStore, api: Arc<Api>) {
    let mut running: HashMap<PathBuf, (Grant, JoinHandle<()>)> = HashMap::new();
    loop {
        running.retain(|path, (grant, task)| {
            if task.is_finished() || GrantStore::read_path(path).as_ref() != Some(grant) {
                task.abort();
                false
            } else {
                true
            }
        });
        if let Ok(entries) = fs::read_dir(store.dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if running.contains_key(&path) || !entry.file_name().to_str().is_some_and(valid_id)
                {
                    continue;
                }
                if let Some(grant) = GrantStore::read_path(&path) {
                    let task = tokio::spawn(connect(api.clone(), path.clone(), grant.clone()));
                    running.insert(path, (grant, task));
                }
            }
        }
        sleep(Duration::from_millis(250)).await;
    }
}

async fn connect(api: Arc<Api>, path: PathBuf, grant: Grant) {
    let mut sessions = JoinSet::new();
    loop {
        while sessions.try_join_next().is_some() {}
        if sessions.len() >= 8 {
            sessions.join_next().await;
            continue;
        }
        match timeout(Duration::from_secs(50), Channel::listen(&grant)).await {
            Ok(Ok(channel)) => {
                sessions.spawn(serve(api.clone(), path.clone(), grant.clone(), channel));
            }
            _ => sleep(Duration::from_millis(300)).await,
        }
    }
}

async fn serve(api: Arc<Api>, path: PathBuf, grant: Grant, mut channel: Channel) -> Result<()> {
    // One command per connection. No operator/app credentials cross the tunnel.
    let request = timeout(Duration::from_secs(10), channel.recv()).await??;
    if GrantStore::read_path(&path).as_ref() != Some(&grant) {
        return Err("revoked".into());
    }
    let method = request["method"].as_str().ok_or("expected method")?;
    if request["jsonrpc"] != "2.0" || request["id"] != 1 {
        return Err("invalid request".into());
    }
    let params = &request["params"];
    let client = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("invalid client")?;
    let audit = |status: &str| {
        let method_name = find_method(method).map_or("unknown", |m| m.0);
        eprintln!("remote client={client} method={method_name} status={status}");
    };
    let ephemeral_token = token()?;
    let response = |reply| response_envelope(&request["id"], reply);
    if method == "events.subscribe" {
        let topic = params["topic"].as_str().ok_or("expected topic")?;
        let source = params["source"].as_str().unwrap_or(OPERATOR_SOURCE);
        if !(source == OPERATOR_SOURCE || valid_id(source))
            || !grant
                .permissions
                .contains(&remote_event_subscribe_scope(source, topic))
        {
            audit("denied");
            return channel.send(&response(Err(PERMISSION_DENIED))).await;
        }
        audit("subscribed");
        let mut events = api.events.subscribe();
        channel.send(&response(Ok(json!(true)))).await?;
        loop {
            let event = tokio::select! {
                _ = channel.recv() => return Ok(()),
                event = events.recv() => event?,
            };
            if event["topic"] == topic
                && event["source"].as_str().unwrap_or(OPERATOR_SOURCE) == source
            {
                if GrantStore::read_path(&path).as_ref() != Some(&grant) {
                    return Err("revoked".into());
                }
                channel.send(&event_notification(&event)).await?;
            }
        }
    }
    // Allow accepted process transitions to finish even on disconnect.
    let method = method.to_owned();
    let params = params.clone();
    let permissions = grant.permissions.clone();
    let result = tokio::spawn(async move {
        let caller = Caller {
            principal: Principal::Remote,
            token: &ephemeral_token,
            permissions,
        };
        api.dispatch(&caller, &method, &params).await
    })
    .await?;
    audit(match &result {
        Ok(_) => "ok",
        Err(e) if *e == PERMISSION_DENIED => "denied",
        Err(_) => "failed",
    });
    if GrantStore::read_path(&path).as_ref() == Some(&grant) {
        channel.send(&response(result)).await?;
    }
    Ok(())
}
