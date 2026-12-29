use super::*;
use crate::api::dispatch::tests::test_api;
use keyring::{
    credential::{CredentialApi, CredentialBuilderApi},
    mock::MockCredential,
    Credential, Result,
};
use std::{
    any::Any,
    collections::HashMap,
    process::Stdio,
    sync::{Arc, Mutex},
};
use tokio::io::AsyncWriteExt;

// keyring's built-in mock forgets values each time an Entry is reopened.
#[derive(Default)]
struct Store(Mutex<HashMap<String, Arc<MockCredential>>>);
struct Record(Arc<MockCredential>);

impl CredentialBuilderApi for Store {
    fn build(&self, _: Option<&str>, service: &str, user: &str) -> Result<Box<Credential>> {
        assert_eq!(service, "akbuzat.app-secret.v1");
        let record = self
            .0
            .lock()
            .unwrap()
            .entry(user.into())
            .or_default()
            .clone();
        Ok(Box::new(Record(record)))
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}
impl CredentialApi for Record {
    fn set_secret(&self, value: &[u8]) -> Result<()> {
        self.0.set_secret(value)
    }
    fn get_secret(&self) -> Result<Vec<u8>> {
        self.0.get_secret()
    }
    fn delete_credential(&self) -> Result<()> {
        self.0.delete_credential()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[tokio::test]
#[ignore = "tests/api/secrets runs this alone because keyring's builder is process-wide"]
async fn secrets_http_cli() -> akbuzat_core::Result<()> {
    keyring::set_default_credential_builder(Box::<Store>::default());
    #[cfg(unix)]
    check_first_live_secret_grant().await?;
    let (api, session) = test_api(&[SECRETS_READ, SECRETS_WRITE]);
    session.lock().unwrap().secret_scope = Some("demo".into());
    let (_, other) = test_api(&[SECRETS_READ, SECRETS_WRITE]);
    {
        let mut s = other.lock().unwrap();
        s.secret_scope = Some("second".into());
        s.token = Some("other".into());
    }
    api.sessions.write().unwrap().insert("second".into(), other);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/api/v1/rpc", listener.local_addr()?);
    let router = crate::api::transport::router(Arc::new(api));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = akbuzat_sdk::AkbuzatClient::connect(&url, "app-secret")?;
    let second = akbuzat_sdk::AkbuzatClient::connect(&url, "other")?;
    assert!(client.secrets_available().await?);
    assert_eq!(client.secrets_get("key").await?, None);
    let mut child = tokio::process::Command::new("akbuzat")
        .env("AKBUZAT_API", &url)
        .env("AKBUZAT_TOKEN", "app-secret")
        .args(["secrets", "set", "key"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(b"fixture\n").await?;
    let output = child.wait_with_output().await?;
    assert!(output.status.success());
    assert_eq!(output.stdout, b"true\n");
    assert!(output.stderr.is_empty());
    assert_eq!(
        client.secrets_get("key").await?.as_deref(),
        Some("fixture\n")
    );
    assert_eq!(second.secrets_get("key").await?, None);
    assert!(client.secrets_set("key", "updated").await?);
    assert_eq!(client.secrets_get("key").await?.as_deref(), Some("updated"));
    assert!(client.secrets_set("key", "").await.is_err());
    {
        let mut s = session.lock().unwrap();
        s.reset();
        s.token = Some("restarted".into());
        s.secret_scope = Some("demo".into());
    }
    assert!(client.secrets_get("key").await.is_err());
    let client = akbuzat_sdk::AkbuzatClient::connect(&url, "restarted")?;
    assert_eq!(client.secrets_get("key").await?.as_deref(), Some("updated"));
    assert!(client.secrets_delete("key").await?);
    assert!(!client.secrets_delete("key").await?);
    assert_eq!(client.secrets_get("key").await?, None);
    server.abort();
    Ok(())
}

#[cfg(unix)]
async fn check_first_live_secret_grant() -> akbuzat_core::Result<()> {
    use crate::runtime::{endpoint::Endpoint, process::Instance};
    use serde_json::json;

    let app = toml::from_str(
        r#"
        id = "demo"
        argv = ["sleep", "30"]
        cwd = "."
        lifetime = "manual"
        transport = "none"
        ready_check = "none"
    "#,
    )?;
    let dir = std::env::temp_dir();
    let endpoint = Endpoint::new_for_app(&app, &dir, 99)?;
    let mut instance = Instance::new(app, endpoint, None);
    instance.runtime_dir = Some(dir);
    assert!(instance.ensure(true).await?);
    let (api, _) = test_api(&[]);
    api.sessions
        .write()
        .unwrap()
        .insert("demo".into(), instance.session.clone());
    let token = instance.session.lock().unwrap().token.clone().unwrap();
    let probe = || async {
        let caller = api.identify(&token).unwrap();
        api.dispatch(&caller, "secrets.available", &json!({})).await
    };
    assert_eq!(probe().await, Err(PERMISSION_DENIED));
    instance
        .session
        .lock()
        .unwrap()
        .permissions
        .push(SECRETS_READ.into());
    let result = probe().await;
    instance.stop().await;
    assert_eq!(result, Ok(json!(true)));
    Ok(())
}
