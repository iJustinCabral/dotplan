mod tui;

use crate::plan::parse_document;
use anyhow::{anyhow, Context, Result};
use clap::Args;
use reqwest::header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};
use reqwest::StatusCode;
use russh::keys::{Algorithm, HashAlg, PrivateKey};
use russh::server::{Auth, ChannelOpenHandle, Handler, Msg, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, MethodKind, MethodSet, Pty};
use std::collections::{BTreeMap, HashMap};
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

    /// HTTP(S) URL, local plan.txt file, .plans/ directory, or JSON manifest URL (defaults to config.plan_path)
    #[arg(long)]
    pub source: Option<String>,

    /// Default user handle to serve in multi-user mode when SSH username doesn't match (defaults to merged team view)
    #[arg(long)]
    pub default_user: Option<String>,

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
    HttpManifest(String),
    File(PathBuf),
    Directory(PathBuf),
}

impl PlanSource {
    fn parse(raw: &str) -> Self {
        if raw.starts_with("http://") || raw.starts_with("https://") {
            let path_part = raw.split('?').next().unwrap_or(raw);
            if path_part.ends_with(".json") {
                Self::HttpManifest(raw.to_string())
            } else {
                Self::Http(raw.to_string())
            }
        } else {
            let path = PathBuf::from(raw);
            if path.is_dir() {
                Self::Directory(path)
            } else {
                Self::File(path)
            }
        }
    }

    fn is_multi_user(&self) -> bool {
        matches!(self, Self::Directory(_) | Self::HttpManifest(_))
    }
}

const MAX_PLAN_BYTES: usize = 512 * 1024;

async fn fetch_http_cached(
    client: &reqwest::Client,
    url: &str,
    cache: &mut HttpCacheHeaders,
) -> Result<FetchOutcome> {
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

    if let Some(len) = resp.content_length() {
        if len > MAX_PLAN_BYTES as u64 {
            return Err(anyhow!(
                "response from {url} exceeds max plan size ({len} > {MAX_PLAN_BYTES} bytes)"
            ));
        }
    }

    let next_etag = resp
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let next_last_mod = resp
        .headers()
        .get(LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);

    let bytes = resp
        .bytes()
        .await
        .with_context(|| format!("failed reading HTTP body from {url}"))?;
    if bytes.len() > MAX_PLAN_BYTES {
        return Err(anyhow!(
            "response from {url} exceeds max plan size ({} > {MAX_PLAN_BYTES} bytes)",
            bytes.len()
        ));
    }

    let body = String::from_utf8(bytes.to_vec())
        .with_context(|| format!("response from {url} is not valid UTF-8"))?;

    if let Some(etag) = next_etag {
        cache.etag = Some(etag);
    }
    if let Some(lm) = next_last_mod {
        cache.last_modified = Some(lm);
    }

    Ok(FetchOutcome::Updated(body))
}

fn load_directory_plans(dir: &Path) -> Result<BTreeMap<String, String>> {
    let mut users = BTreeMap::new();
    let entries = fs::read_dir(dir)
        .with_context(|| format!("failed to read plans directory {}", dir.display()))?;

    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name.starts_with('.') {
            continue;
        }
        let Some(handle) = file_name.strip_suffix(".txt") else {
            continue;
        };
        if handle.is_empty() {
            continue;
        }
        match fs::read_to_string(&path) {
            Ok(content) => {
                users.insert(handle.to_ascii_lowercase(), content);
            }
            Err(err) => {
                warn!(path = %path.display(), error = %err, "failed reading user plan file");
            }
        }
    }

    Ok(users)
}

#[derive(Debug, serde::Deserialize)]
struct DirectoryManifestEntry {
    handle: String,
    plan_url: String,
}

#[derive(Debug, serde::Deserialize)]
#[serde(untagged)]
enum ManifestFormat {
    Directory(Vec<DirectoryManifestEntry>),
    Wrapped { users: BTreeMap<String, String> },
    Flat(BTreeMap<String, String>),
}

fn is_valid_handle(handle: &str) -> bool {
    !handle.is_empty()
        && handle.len() <= 32
        && !matches!(handle, "team" | "all" | "ring")
        && handle
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn parse_manifest_entries(raw: &str) -> Result<BTreeMap<String, String>> {
    let parsed: ManifestFormat = serde_json::from_str(raw)?;
    let raw_pairs: Vec<(String, String)> = match parsed {
        ManifestFormat::Directory(entries) => entries
            .into_iter()
            .map(|e| (e.handle, e.plan_url))
            .collect(),
        ManifestFormat::Wrapped { users } => users.into_iter().collect(),
        ManifestFormat::Flat(users) => users.into_iter().collect(),
    };

    let mut clean = BTreeMap::new();
    for (handle, target) in raw_pairs {
        let key = handle.trim().to_ascii_lowercase();
        let target = target.trim().to_string();
        if !is_valid_handle(&key) || target.is_empty() {
            continue;
        }
        clean.insert(key, target);
    }
    Ok(clean)
}

fn resolve_manifest_url(manifest_url: &str, target: &str) -> Result<String> {
    let url = if target.starts_with("http://") || target.starts_with("https://") {
        reqwest::Url::parse(target).with_context(|| format!("invalid target URL {target}"))?
    } else {
        let base = reqwest::Url::parse(manifest_url)
            .with_context(|| format!("invalid manifest URL {manifest_url}"))?;
        base.join(target)
            .with_context(|| format!("failed resolving {target} relative to {manifest_url}"))?
    };

    if !matches!(url.scheme(), "http" | "https") {
        return Err(anyhow!("unsupported URL scheme `{}` in manifest", url.scheme()));
    }
    Ok(url.into())
}

#[derive(Debug, Default)]
struct ManifestPollState {
    manifest_cache: HttpCacheHeaders,
    entries: BTreeMap<String, String>,
    user_caches: HashMap<String, HttpCacheHeaders>,
}

async fn poll_manifest(
    client: &reqwest::Client,
    manifest_url: &str,
    state: &mut ManifestPollState,
    prev_users: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>> {
    match fetch_http_cached(client, manifest_url, &mut state.manifest_cache).await {
        Ok(FetchOutcome::Updated(raw)) => {
            state.entries = parse_manifest_entries(&raw).with_context(|| {
                format!("failed to parse multi-user JSON manifest from {manifest_url}")
            })?;
        }
        Ok(FetchOutcome::NotModified) => {
            debug!(manifest = %manifest_url, "manifest unchanged (HTTP 304 Not Modified)");
        }
        Err(err) => {
            if state.entries.is_empty() {
                return Err(err);
            }
            warn!(manifest = %manifest_url, error = %err, "manifest poll failed; using last known member list");
        }
    }

    let mut result = BTreeMap::new();
    for (key, target) in &state.entries {
        let url = match resolve_manifest_url(manifest_url, target) {
            Ok(u) => u,
            Err(err) => {
                warn!(user = %key, target = %target, error = %err, "skipping invalid manifest URL");
                continue;
            }
        };
        let cache = state.user_caches.entry(url.clone()).or_default();
        match fetch_http_cached(client, &url, cache).await {
            Ok(FetchOutcome::Updated(text)) => {
                result.insert(key.clone(), text);
            }
            Ok(FetchOutcome::NotModified) => {
                if let Some(prev) = prev_users.get(key) {
                    result.insert(key.clone(), prev.clone());
                }
            }
            Err(err) => {
                warn!(user = %key, url = %url, error = %err, "failed polling user plan; keeping previous copy");
                if let Some(prev) = prev_users.get(key) {
                    result.insert(key.clone(), prev.clone());
                }
            }
        }
    }

    Ok(result)
}

#[derive(Debug, Clone)]
enum StoreState {
    Solo(String),
    Multi {
        users: BTreeMap<String, String>,
        default_user: Option<String>,
    },
}

/// Thread-safe plan cache supporting both solo mode and multi-user `.plans/` mode.
#[derive(Debug, Clone)]
struct PlanStore {
    state: Arc<RwLock<StoreState>>,
}

impl PlanStore {
    fn new_solo(initial: String) -> Self {
        Self {
            state: Arc::new(RwLock::new(StoreState::Solo(initial))),
        }
    }

    fn new_multi(users: BTreeMap<String, String>, default_user: Option<String>) -> Self {
        Self {
            state: Arc::new(RwLock::new(StoreState::Multi {
                users,
                default_user: default_user.map(|u| u.trim().to_ascii_lowercase()),
            })),
        }
    }

    async fn set_solo(&self, content: String) {
        let mut guard = self.state.write().await;
        *guard = StoreState::Solo(content);
    }

    async fn set_multi(&self, users: BTreeMap<String, String>) {
        let mut guard = self.state.write().await;
        if let StoreState::Multi {
            users: ref mut cur, ..
        } = *guard
        {
            *cur = users;
        }
    }

    async fn snapshot_multi(&self) -> BTreeMap<String, String> {
        let guard = self.state.read().await;
        match &*guard {
            StoreState::Multi { users, .. } => users.clone(),
            StoreState::Solo(_) => BTreeMap::new(),
        }
    }

    async fn list_views(&self) -> Vec<String> {
        let guard = self.state.read().await;
        match &*guard {
            StoreState::Solo(_) => Vec::new(),
            StoreState::Multi { users, .. } => {
                let mut views = Vec::with_capacity(users.len() + 1);
                views.push("team".to_string());
                views.extend(users.keys().cloned());
                views
            }
        }
    }

    async fn resolve_initial_view(&self, user: Option<&str>) -> Option<String> {
        let guard = self.state.read().await;
        match &*guard {
            StoreState::Solo(_) => None,
            StoreState::Multi {
                users,
                default_user,
            } => {
                let normalized = user
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_ascii_lowercase);
                if let Some(ref handle) = normalized {
                    if matches!(handle.as_str(), "team" | "all" | "ring") {
                        return Some("team".to_string());
                    }
                    if users.contains_key(handle) {
                        return Some(handle.clone());
                    }
                }
                if let Some(def) = default_user {
                    if users.contains_key(def) {
                        return Some(def.clone());
                    }
                }
                Some("team".to_string())
            }
        }
    }

    async fn get(&self, user: Option<&str>) -> String {
        let guard = self.state.read().await;
        match &*guard {
            StoreState::Solo(content) => content.clone(),
            StoreState::Multi {
                users,
                default_user,
            } => {
                let normalized = user
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_ascii_lowercase);

                if let Some(ref handle) = normalized {
                    if matches!(handle.as_str(), "team" | "all" | "ring") {
                        return render_merged_team_plan(users);
                    }
                    if let Some(plan) = users.get(handle) {
                        return plan.clone();
                    }
                }

                if let Some(def) = default_user {
                    if let Some(plan) = users.get(def) {
                        return plan.clone();
                    }
                }

                render_merged_team_plan(users)
            }
        }
    }
}

/// Build a clean, plain-text merged team `.plan` ordered newest-first by date across all members.
fn render_merged_team_plan(users: &BTreeMap<String, String>) -> String {
    if users.is_empty() {
        return "Team: 0 members\n\nPlan:\n(no .txt plan files found)\n".to_string();
    }

    let handles: Vec<&str> = users.keys().map(String::as_str).collect();
    let mut latest_updated: Option<String> = None;

    // date -> Vec<(section_heading, Vec<formatted_entry>)>
    let mut by_date: BTreeMap<String, Vec<(String, Vec<String>)>> = BTreeMap::new();

    for (handle, raw) in users {
        let doc = parse_document(raw);
        if let Some(upd) = doc.updated {
            if latest_updated.as_ref().is_none_or(|cur| upd > *cur) {
                latest_updated = Some(upd);
            }
        }

        for section in doc.sections {
            if section.entries.is_empty() {
                continue;
            }
            let heading = match &doc.project {
                Some(proj) => format!("{} · {}", handle, proj),
                None => handle.clone(),
            };
            let formatted: Vec<String> = section
                .entries
                .into_iter()
                .map(|e| format!("{}{}", e.kind.prefix(), e.text))
                .collect();
            by_date
                .entry(section.date)
                .or_default()
                .push((heading, formatted));
        }
    }

    let mut out = String::new();
    out.push_str(&format!(
        "Team: {} member{} ({})\n",
        handles.len(),
        if handles.len() == 1 { "" } else { "s" },
        handles.join(", ")
    ));
    if let Some(upd) = latest_updated {
        out.push_str(&format!("Updated: {}\n", upd));
    }
    out.push_str(&format!(
        "Members: {}\n\nPlan:\n",
        handles
            .iter()
            .map(|h| format!("ssh {h}@<host>"))
            .collect::<Vec<_>>()
            .join(" · ")
    ));

    let mut first_date = true;
    for (date, blocks) in by_date.into_iter().rev() {
        if !first_date {
            out.push('\n');
        }
        first_date = false;
        if !date.is_empty() {
            out.push_str(&format!("[{}]\n", date));
        }
        for (i, (heading, entries)) in blocks.into_iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&format!("# {}\n", heading));
            for entry in entries {
                out.push_str(&entry);
                out.push('\n');
            }
        }
    }

    out
}

struct ChannelState {
    pty: Option<(u16, u16)>,
    tui: Option<PlanTui>,
    active_view: Option<String>,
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
        session.channel_success(channel)?;

        let content = self.store.get(self.username.as_deref()).await;
        let views = self.store.list_views().await;
        let initial_view = self.store.resolve_initial_view(self.username.as_deref()).await;
        let pty = self.channels.get(&channel).and_then(|c| c.pty);

        if let Some((cols, rows)) = pty {
            let mut viewer = PlanTui::new_with_views(
                content,
                cols,
                rows,
                views,
                initial_view.as_deref(),
            )?;
            let frame = viewer.enter()?;
            session.data(channel, frame)?;
            if let Some(state) = self.channels.get_mut(&channel) {
                state.tui = Some(viewer);
                state.active_view = initial_view;
            }
        } else {
            session.data(channel, content.into_bytes())?;
            session.exit_status_request(channel, 0)?;
            session.eof(channel)?;
            session.close(channel)?;
            self.channels.remove(&channel);
        }

        Ok(())
    }
}

impl Handler for ConnectionHandler {
    type Error = anyhow::Error;

    async fn auth_none(&mut self, user: &str) -> Result<Auth, Self::Error> {
        self.username = Some(user.to_string());
        Ok(Auth::Accept)
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        _key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        self.username = Some(user.to_string());
        Ok(Auth::Accept)
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _submethods: &str,
        _response: Option<russh::server::Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        self.username = Some(user.to_string());
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(
            channel.id(),
            ChannelState {
                pty: None,
                tui: None,
                active_view: None,
            },
        );
        reply.accept().await;
        Ok(())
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
        session.channel_success(channel)?;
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
                session.data(channel, bytes)?;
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
                session.data(channel, bytes)?;
            }
            TuiOutcome::Refresh => {
                let target = self
                    .channels
                    .get(&channel)
                    .and_then(|c| c.active_view.clone())
                    .or_else(|| self.username.clone());
                let latest = self.store.get(target.as_deref()).await;
                let views = self.store.list_views().await;
                if let Some(viewer) = self.channels.get_mut(&channel).and_then(|c| c.tui.as_mut()) {
                    viewer.set_views(views, target.as_deref());
                    viewer.set_content(latest);
                    let frame = viewer.render()?;
                    session.data(channel, frame)?;
                }
            }
            TuiOutcome::SwitchView(view_handle) => {
                let latest = self.store.get(Some(&view_handle)).await;
                let views = self.store.list_views().await;
                if let Some(state) = self.channels.get_mut(&channel) {
                    state.active_view = Some(view_handle.clone());
                    if let Some(viewer) = state.tui.as_mut() {
                        viewer.set_views(views, Some(&view_handle));
                        viewer.set_content(latest);
                        let frame = viewer.render()?;
                        session.data(channel, frame)?;
                    }
                }
            }
            TuiOutcome::Quit(leave_bytes) => {
                self.channels.remove(&channel);
                session.data(channel, leave_bytes)?;
                session.exit_status_request(channel, 0)?;
                session.eof(channel)?;
                session.close(channel)?;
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
    let fingerprint = host_key.fingerprint(HashAlg::Sha256).to_string();

    let http_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(concat!("dotplan/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("failed to initialize HTTP client")?;

    let mut solo_cache = HttpCacheHeaders::default();
    let mut manifest_state = ManifestPollState::default();

    let store = match &source {
        PlanSource::Http(url) => {
            let initial = match fetch_http_cached(&http_client, url, &mut solo_cache).await {
                Ok(FetchOutcome::Updated(text)) => text,
                Ok(FetchOutcome::NotModified) => String::new(),
                Err(err) => {
                    warn!(error = %err, source = %source_raw, "initial plan fetch failed; serving placeholder until next poll succeeds");
                    "Plan temporarily unavailable. Retrying shortly.\n".to_string()
                }
            };
            PlanStore::new_solo(initial)
        }
        PlanSource::File(path) => {
            let initial = match tokio::fs::read_to_string(path).await {
                Ok(text) => text,
                Err(err) => {
                    warn!(error = %err, source = %source_raw, "initial plan read failed; serving placeholder until next poll succeeds");
                    "Plan temporarily unavailable. Retrying shortly.\n".to_string()
                }
            };
            PlanStore::new_solo(initial)
        }
        PlanSource::Directory(dir) => {
            let users = match load_directory_plans(dir) {
                Ok(map) => map,
                Err(err) => {
                    warn!(error = %err, source = %source_raw, "initial directory scan failed");
                    BTreeMap::new()
                }
            };
            PlanStore::new_multi(users, args.default_user.clone())
        }
        PlanSource::HttpManifest(url) => {
            let empty = BTreeMap::new();
            let users = match poll_manifest(&http_client, url, &mut manifest_state, &empty).await {
                Ok(map) => map,
                Err(err) => {
                    warn!(error = %err, source = %source_raw, "initial manifest fetch failed");
                    BTreeMap::new()
                }
            };
            PlanStore::new_multi(users, args.default_user.clone())
        }
    };

    let poll_interval = Duration::from_secs(args.poll_secs.max(1));

    // Spawn background poller task.
    {
        let store = store.clone();
        let source = source.clone();
        let client = http_client.clone();
        let source_label = source_raw.to_string();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(poll_interval);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                match &source {
                    PlanSource::Http(url) => {
                        match fetch_http_cached(&client, url, &mut solo_cache).await {
                            Ok(FetchOutcome::Updated(text)) => store.set_solo(text).await,
                            Ok(FetchOutcome::NotModified) => {
                                debug!(source = %source_label, "plan unchanged (HTTP 304 Not Modified)");
                            }
                            Err(err) => {
                                warn!(error = %err, source = %source_label, "plan poll failed; keeping last known good copy");
                            }
                        }
                    }
                    PlanSource::File(path) => match tokio::fs::read_to_string(path).await {
                        Ok(text) => store.set_solo(text).await,
                        Err(err) => {
                            warn!(error = %err, source = %source_label, "plan read failed; keeping last known good copy");
                        }
                    },
                    PlanSource::Directory(dir) => match load_directory_plans(dir) {
                        Ok(users) => store.set_multi(users).await,
                        Err(err) => {
                            warn!(error = %err, source = %source_label, "directory poll failed; keeping last known good copies");
                        }
                    },
                    PlanSource::HttpManifest(url) => {
                        let prev = store.snapshot_multi().await;
                        match poll_manifest(&client, url, &mut manifest_state, &prev).await {
                            Ok(users) => store.set_multi(users).await,
                            Err(err) => {
                                warn!(error = %err, source = %source_label, "manifest poll failed; keeping last known good copies");
                            }
                        }
                    }
                }
            }
        });
    }

    let ssh_config = Arc::new(russh::server::Config {
        server_id: russh::SshId::Standard(
            concat!("SSH-2.0-dotplan_", env!("CARGO_PKG_VERSION")).into(),
        ),
        methods: MethodSet::from(
            &[
                MethodKind::None,
                MethodKind::PublicKey,
                MethodKind::KeyboardInteractive,
            ][..],
        ),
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
        mode = if source.is_multi_user() { "multi-user" } else { "solo" },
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
pub fn load_or_generate_host_key(path: &Path) -> Result<PrivateKey> {
    if path.exists() {
        let key = russh::keys::load_secret_key(path, None)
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

    let key = PrivateKey::random(&mut russh::keys::key::safe_rng(), Algorithm::Ed25519)
        .context("failed to generate Ed25519 host key")?;

    let mut pem = Vec::new();
    russh::keys::encode_pkcs8_pem(&key, &mut pem).context("failed to encode Ed25519 host key")?;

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
        assert_eq!(generated.public_key(), reloaded.public_key());
        assert!(generated
            .fingerprint(HashAlg::Sha256)
            .to_string()
            .starts_with("SHA256:"));
    }

    #[tokio::test]
    async fn loads_multi_user_directory_and_merges_team_view() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("alice.txt"),
            "Login: alice\nProject: Rover\nUpdated: 2026-12-16\n\nPlan:\n[2026-12-16]\n* Built chassis\n",
        )
        .unwrap();
        fs::write(
            dir.path().join("bob.txt"),
            "Login: bob\nProject: Firmware\nUpdated: 2026-12-15\n\nPlan:\n[2026-12-15]\n- Calibrate IMU\n",
        )
        .unwrap();
        // Hidden files should be ignored.
        fs::write(dir.path().join(".secret.txt"), "ignore me").unwrap();

        let users = load_directory_plans(dir.path()).unwrap();
        assert_eq!(users.len(), 2);

        let store = PlanStore::new_multi(users, None);
        let alice = store.get(Some("Alice")).await;
        assert!(alice.contains("Project: Rover"));

        let bob = store.get(Some("bob")).await;
        assert!(bob.contains("Project: Firmware"));

        let merged = store.get(Some("team")).await;
        assert!(merged.contains("Team: 2 members (alice, bob)"));
        assert!(merged.contains("Updated: 2026-12-16"));
        assert!(merged.contains("[2026-12-16]\n# alice · Rover\n* Built chassis\n"));
        assert!(merged.contains("[2026-12-15]\n# bob · Firmware\n- Calibrate IMU\n"));

        let ring = store.get(Some("ring")).await;
        assert_eq!(ring, merged);
    }

    #[test]
    fn parses_directory_json_array_and_validates_handles() {
        let directory_json = r#"[
            {"handle": "Justin", "name": "Justin", "plan_url": "https://bytescience.org/plan.txt"},
            {"handle": "alice-dev", "plan_url": "https://alice.dev/plan.txt"},
            {"handle": "ring", "plan_url": "https://evil.example/plan.txt"},
            {"handle": "../bad", "plan_url": "https://evil.example/plan.txt"}
        ]"#;
        let parsed = parse_manifest_entries(directory_json).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed.get("justin").map(String::as_str),
            Some("https://bytescience.org/plan.txt")
        );
        assert_eq!(
            parsed.get("alice-dev").map(String::as_str),
            Some("https://alice.dev/plan.txt")
        );
        assert!(!parsed.contains_key("ring"));

        // Flat and wrapped objects still work.
        let flat = r#"{"bob": "https://bob.dev/plan.txt"}"#;
        assert_eq!(
            parse_manifest_entries(flat).unwrap().get("bob").map(String::as_str),
            Some("https://bob.dev/plan.txt")
        );
        let wrapped = r#"{"users": {"carol": "carol.txt"}}"#;
        assert_eq!(
            parse_manifest_entries(wrapped).unwrap().get("carol").map(String::as_str),
            Some("carol.txt")
        );
    }
}
