mod tui;

use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use clap::Args;
use reqwest::header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};
use reqwest::StatusCode;
use russh::server::{Auth, Handler, Msg, Session};
use russh::{Channel, ChannelId, CryptoVec, MethodSet, Pty};
use russh_keys::key::{KeyPair, PublicKey};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{RwLock, Semaphore};
use tracing::{debug, info, warn};
use tui::{PlanTui, TuiOutcome};

#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Address and port to listen on
    #[arg(long, default_value = "0.0.0.0:2222")]
    pub listen: String,

    /// HTTP(S) URL or local file path to plan.txt (defaults to config.plan_path)
    #[arg(long)]
    pub source: Option<String>,

    /// Background source polling interval in seconds
    #[arg(long, default_value_t = 60)]
    pub poll_secs: u64,

    /// Path to the Ed25519 SSH host key (generated with 0600 permissions if absent)
    #[arg(long, default_value = "./dotplan_host_key")]
    pub host_key: PathBuf,

    /// Per-connection idle timeout in seconds
    #[arg(long, default_value_t = 300)]
    pub idle_timeout_secs: u64,

    /// Maximum number of concurrent SSH connections
    #[arg(long, default_value_t = 64)]
    pub max_connections: usize,
}

#[derive(Debug, Default, Clone)]
struct HttpCacheHeaders {
    etag: Option<String>,
    last_modified: Option<String>,
}

enum FetchOutcome {
    Updated(String),
    NotModified,
}

#[derive(Debug, Clone)]
enum PlanSource {
    Http(String),
    File(PathBuf),
}

impl PlanSource {
    fn parse(raw: &str) -> Self {
        if raw.starts_with("http://") || raw.starts_with("https://") {
            Self::Http(raw.to_string())
        } else {
            Self::File(PathBuf::from(raw))
        }
    }

    async fn fetch(
        &self,
        client: &reqwest::Client,
        cache: &mut HttpCacheHeaders,
    ) -> Result<FetchOutcome> {
        match self {
            PlanSource::Http(url) => {
                let mut req = client.get(url);
                if let Some(etag) = &cache.etag {
                    req = req.header(IF_NONE_MATCH, etag);
                }
                if let Some(last_mod) = &cache.last_modified {
                    req = req.header(IF_MODIFIED_SINCE, last_mod);
                }

                let resp = req
                    .send()
                    .await
                    .with_context(|| format!("HTTP request failed for {url}"))?;
                let status = resp.status();

                if status == StatusCode::NOT_MODIFIED {
                    return Ok(FetchOutcome::NotModified);
                }
                if !status.is_success() {
                    return Err(anyhow!("HTTP {status} when fetching {url}"));
                }

                if let Some(etag) = resp.headers().get(ETAG).and_then(|v| v.to_str().ok()) {
                    cache.etag = Some(etag.to_string());
                }
                if let Some(lm) = resp
                    .headers()
                    .get(LAST_MODIFIED)
                    .and_then(|v| v.to_str().ok())
                {
                    cache.last_modified = Some(lm.to_string());
                }

                let body = resp
                    .text()
                    .await
                    .with_context(|| format!("failed reading HTTP body from {url}"))?;
                Ok(FetchOutcome::Updated(body))
            }
            PlanSource::File(path) => {
                let body = tokio::fs::read_to_string(path).await.with_context(|| {
                    format!("failed reading local plan file {}", path.display())
                })?;
                Ok(FetchOutcome::Updated(body))
            }
        }
    }
}

/// Thread-safe plan cache structured so per-user lookup (`<user>.txt`) can be added
/// without changing the SSH handler interface.
#[derive(Debug, Clone)]
struct PlanStore {
    default_plan: Arc<RwLock<String>>,
}

impl PlanStore {
    fn new(initial: String) -> Self {
        Self {
            default_plan: Arc::new(RwLock::new(initial)),
        }
    }

    async fn set_default(&self, content: String) {
        let mut guard = self.default_plan.write().await;
        *guard = content;
    }

    /// Solo mode serves the configured `plan.txt` regardless of the SSH username.
    async fn get(&self, _user: Option<&str>) -> String {
        self.default_plan.read().await.clone()
    }
}

struct ChannelState {
    pty: Option<(u16, u16)>,
    tui: Option<PlanTui>,
}

struct ConnectionHandler {
    store: PlanStore,
    username: Option<String>,
    channels: HashMap<ChannelId, ChannelState>,
}

impl ConnectionHandler {
    fn new(store: PlanStore) -> Self {
        Self {
            store,
            username: None,
            channels: HashMap::new(),
        }
    }

    async fn start_channel(&mut self, channel: ChannelId, session: &mut Session) -> Result<()> {
        session.channel_success(channel);

        let content = self.store.get(self.username.as_deref()).await;
        let pty = self.channels.get(&channel).and_then(|c| c.pty);

        if let Some((cols, rows)) = pty {
            let mut viewer = PlanTui::new(content, cols, rows)?;
            let frame = viewer.enter()?;
            session.data(channel, CryptoVec::from_slice(&frame));
            if let Some(state) = self.channels.get_mut(&channel) {
                state.tui = Some(viewer);
            }
        } else {
            session.data(channel, CryptoVec::from_slice(content.as_bytes()));
            session.exit_status_request(channel, 0);
            session.eof(channel);
            session.close(channel);
            self.channels.remove(&channel);
        }

        Ok(())
    }
}

#[async_trait]
impl Handler for ConnectionHandler {
    type Error = anyhow::Error;

    async fn auth_none(&mut self, user: &str) -> Result<Auth, Self::Error> {
        self.username = Some(user.to_string());
        Ok(Auth::Accept)
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        _public_key: &PublicKey,
    ) -> Result<Auth, Self::Error> {
        self.username = Some(user.to_string());
        Ok(Auth::Accept)
    }

    async fn auth_keyboard_interactive(
        &mut self,
        user: &str,
        _submethods: &str,
        _response: Option<russh::server::Response<'async_trait>>,
    ) -> Result<Auth, Self::Error> {
        self.username = Some(user.to_string());
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.channels.insert(
            channel.id(),
            ChannelState {
                pty: None,
                tui: None,
            },
        );
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let cols = if col_width == 0 {
            80
        } else {
            col_width.min(u16::MAX as u32) as u16
        };
        let rows = if row_height == 0 {
            24
        } else {
            row_height.min(u16::MAX as u32) as u16
        };
        if let Some(state) = self.channels.get_mut(&channel) {
            state.pty = Some((cols, rows));
        }
        session.channel_success(channel);
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.start_channel(channel, session).await
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        _data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.start_channel(channel, session).await
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let cols = if col_width == 0 {
            80
        } else {
            col_width.min(u16::MAX as u32) as u16
        };
        let rows = if row_height == 0 {
            24
        } else {
            row_height.min(u16::MAX as u32) as u16
        };
        if let Some(state) = self.channels.get_mut(&channel) {
            state.pty = Some((cols, rows));
            if let Some(viewer) = state.tui.as_mut() {
                let bytes = viewer.resize(cols, rows)?;
                session.data(channel, CryptoVec::from_slice(&bytes));
            }
        }
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let outcome = {
            let Some(viewer) = self.channels.get_mut(&channel).and_then(|c| c.tui.as_mut()) else {
                return Ok(());
            };
            viewer.handle_bytes(data)?
        };

        match outcome {
            TuiOutcome::Ignored => {}
            TuiOutcome::Redraw(bytes) => {
                session.data(channel, CryptoVec::from_slice(&bytes));
            }
            TuiOutcome::Refresh => {
                let latest = self.store.get(self.username.as_deref()).await;
                if let Some(viewer) = self.channels.get_mut(&channel).and_then(|c| c.tui.as_mut()) {
                    viewer.set_content(latest);
                    let frame = viewer.render()?;
                    session.data(channel, CryptoVec::from_slice(&frame));
                }
            }
            TuiOutcome::Quit(leave_bytes) => {
                self.channels.remove(&channel);
                session.data(channel, CryptoVec::from_slice(&leave_bytes));
                session.exit_status_request(channel, 0);
                session.eof(channel);
                session.close(channel);
            }
        }

        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.remove(&channel);
        Ok(())
    }
}

pub async fn run_server(args: ServeArgs) -> Result<()> {
    init_tracing();

    let source_raw = args
        .source
        .as_deref()
        .ok_or_else(|| anyhow!("--source is required when no config.toml is available"))?;
    let source = PlanSource::parse(source_raw);

    let host_key = load_or_generate_host_key(&args.host_key)?;
    let fingerprint = host_key
        .clone_public_key()
        .map(|pk| format!("SHA256:{}", pk.fingerprint()))
        .unwrap_or_else(|_| "unknown".to_string());

    let http_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(concat!("dotplan/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("failed to initialize HTTP client")?;

    let mut cache_headers = HttpCacheHeaders::default();
    let initial_content = match source.fetch(&http_client, &mut cache_headers).await {
        Ok(FetchOutcome::Updated(text)) => text,
        Ok(FetchOutcome::NotModified) => String::new(),
        Err(err) => {
            warn!(error = %err, source = %source_raw, "initial plan fetch failed; serving placeholder until next poll succeeds");
            "Plan temporarily unavailable. Retrying shortly.\n".to_string()
        }
    };

    let store = PlanStore::new(initial_content);
    let poll_interval = Duration::from_secs(args.poll_secs.max(1));

    // Spawn background poller task with conditional HTTP caching (ETag / If-Modified-Since).
    {
        let store = store.clone();
        let source = source.clone();
        let client = http_client.clone();
        let source_label = source_raw.to_string();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(poll_interval);
            // Skip immediate first tick since we already performed the initial fetch.
            ticker.tick().await;
            loop {
                ticker.tick().await;
                match source.fetch(&client, &mut cache_headers).await {
                    Ok(FetchOutcome::Updated(text)) => {
                        store.set_default(text).await;
                    }
                    Ok(FetchOutcome::NotModified) => {
                        debug!(source = %source_label, "plan unchanged (HTTP 304 Not Modified)");
                    }
                    Err(err) => {
                        warn!(
                            error = %err,
                            source = %source_label,
                            "plan poll failed; continuing to serve last known good copy"
                        );
                    }
                }
            }
        });
    }

    let ssh_config = Arc::new(russh::server::Config {
        server_id: russh::SshId::Standard(format!(
            "SSH-2.0-dotplan_{}",
            env!("CARGO_PKG_VERSION")
        )),
        methods: MethodSet::NONE | MethodSet::PUBLICKEY | MethodSet::KEYBOARD_INTERACTIVE,
        keys: vec![host_key],
        inactivity_timeout: Some(Duration::from_secs(args.idle_timeout_secs.max(1))),
        auth_rejection_time: Duration::from_millis(200),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        ..Default::default()
    });

    let listener = TcpListener::bind(&args.listen)
        .await
        .with_context(|| format!("failed to bind SSH server on {}", args.listen))?;

    let max_conns = args.max_connections.max(1);
    let permits = Arc::new(Semaphore::new(max_conns));

    info!(
        listen = %args.listen,
        source = %source_raw,
        host_key_fingerprint = %fingerprint,
        poll_secs = args.poll_secs.max(1),
        idle_timeout_secs = args.idle_timeout_secs.max(1),
        max_connections = max_conns,
        "dotplan SSH server listening"
    );

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("received interrupt signal, shutting down");
                break;
            }
            accept_res = listener.accept() => {
                let (stream, peer) = match accept_res {
                    Ok(pair) => pair,
                    Err(err) => {
                        warn!(error = %err, "failed to accept TCP connection");
                        continue;
                    }
                };

                let Ok(permit) = permits.clone().try_acquire_owned() else {
                    warn!(peer = %peer, max_connections = max_conns, "max connections reached; dropping connection");
                    drop(stream);
                    continue;
                };

                let config = ssh_config.clone();
                let handler = ConnectionHandler::new(store.clone());

                tokio::spawn(async move {
                    let _permit = permit;
                    match russh::server::run_stream(config, stream, handler).await {
                        Ok(session) => {
                            if let Err(err) = session.await {
                                warn!(peer = %peer, error = %err, "SSH session ended with error");
                            }
                        }
                        Err(err) => {
                            warn!(peer = %peer, error = %err, "SSH handshake failed");
                        }
                    }
                });
            }
        }
    }

    Ok(())
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}

/// Load an Ed25519 host key from `path`, or generate and persist one with `0600` permissions.
pub fn load_or_generate_host_key(path: &Path) -> Result<KeyPair> {
    if path.exists() {
        let key = russh_keys::load_secret_key(path, None)
            .with_context(|| format!("failed to load SSH host key from {}", path.display()))?;
        return Ok(key);
    }

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).with_context(|| {
                format!(
                    "failed to create directory for host key {}",
                    parent.display()
                )
            })?;
        }
    }

    let key = KeyPair::generate_ed25519()
        .ok_or_else(|| anyhow!("failed to generate Ed25519 host key"))?;

    let mut pem = Vec::new();
    russh_keys::encode_pkcs8_pem(&key, &mut pem).context("failed to encode Ed25519 host key")?;

    write_key_file_0600(path, &pem)?;
    info!(path = %path.display(), "generated new Ed25519 SSH host key");
    Ok(key)
}

fn write_key_file_0600(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("failed to create host key file at {}", path.display()))?;
        file.write_all(bytes)
            .with_context(|| format!("failed to write host key to {}", path.display()))?;
    }

    #[cfg(not(unix))]
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| format!("failed to create host key file at {}", path.display()))?;
        file.write_all(bytes)
            .with_context(|| format!("failed to write host key to {}", path.display()))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn generates_and_reloads_host_key_with_0600_permissions() {
        let dir = tempdir().unwrap();
        let key_path = dir.path().join("dotplan_host_key");

        let generated = load_or_generate_host_key(&key_path).unwrap();
        assert!(key_path.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let reloaded = load_or_generate_host_key(&key_path).unwrap();
        let pub1 = generated.clone_public_key().unwrap();
        let pub2 = reloaded.clone_public_key().unwrap();
        assert_eq!(pub1, pub2);
        assert!(!pub1.fingerprint().is_empty());
    }
}
