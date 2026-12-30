use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::Serialize;
use sha2::{Digest, Sha256};
use ssh_forward_config::ConfigLock;
use ssh_forward_core::known_hosts_path;
use ssh_forward_ssh::{
    ConnectionSpec,
    files::{Client, Process},
};
use uuid::Uuid;

use super::{
    directory::{self, Listing},
    job::Job,
};
use crate::{runtime::AppState, sftp, snapshot, trust::KnownHostsStage};

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;

const STALE: &str = "配置已变更，请返回服务器列表重新打开 SFTP";
pub(super) const CLOSED: &str = "SFTP 会话已关闭，请重新连接";

#[derive(Default)]
pub(crate) struct FileManager(Mutex<Slot>);

#[derive(Default)]
struct Slot {
    active: Option<Arc<Session>>,
    // Keep only the selection, never the client or a pending trust stage, across disconnects.
    selection: Option<Arc<Selection>>,
}

struct Selection {
    original: Uuid,
    host: String,
    path: PathBuf,
    generation: u64,
    epoch: u64,
    revision: OnceLock<String>,
    expired: AtomicBool,
}

impl FileManager {
    pub(super) fn begin(
        &self,
        mut session: Session,
        expected_session: Option<Uuid>,
        expected_epoch: Option<u64>,
    ) -> Result<Uuid, String> {
        let mut slot = self.0.lock().map_err(|_| CLOSED)?;
        let target = &session.selection;
        if expected_epoch.is_some_and(|epoch| epoch != target.epoch) {
            return Err(STALE.into());
        }
        if let Some(original) = expected_session {
            let saved = slot.selection.as_ref().ok_or(STALE)?;
            if original != saved.original
                || saved.host != target.host
                || saved.path != target.path
                || saved.generation != target.generation
                || saved.epoch != target.epoch
            {
                return Err(STALE.into());
            }
            session.selection = Arc::clone(saved);
        }
        session.current()?;
        let id = session.id;
        slot.selection = Some(Arc::clone(&session.selection));
        let old = slot.active.replace(Arc::new(session));
        drop(slot);
        if let Some(old) = old {
            old.stop();
        }
        Ok(id)
    }

    pub(super) fn get(&self, id: Uuid) -> Result<Arc<Session>, String> {
        let session = self
            .0
            .lock()
            .map_err(|_| CLOSED)?
            .active
            .as_ref()
            .filter(|s| s.id == id)
            .cloned()
            .ok_or(CLOSED)?;
        session.current()?;
        Ok(session)
    }

    pub(crate) fn close(&self, id: Option<Uuid>) {
        if let Ok(mut slot) = self.0.lock() {
            if id.is_none() {
                slot.selection = None;
            }
            let old = slot.active.take_if(|s| id.is_none_or(|id| s.id == id));
            drop(slot);
            if let Some(old) = old {
                old.stop();
            }
        }
    }
}

impl Drop for FileManager {
    fn drop(&mut self) {
        self.close(None);
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum ConnectError {
    Directory { directory: String },
    Stale { stale: bool },
    Fatal(String),
}

impl From<String> for ConnectError {
    fn from(error: String) -> Self {
        if error == STALE {
            Self::Stale { stale: true }
        } else {
            Self::Fatal(error)
        }
    }
}

struct Channel {
    client: Client,
    // A denied home directory must not commit trust or enable writes.
    pending: Option<KnownHostsStage>,
}

pub(super) struct Session {
    id: Uuid,
    selection: Arc<Selection>,
    state: AppState,
    process: OnceLock<Arc<Process>>,
    client: Mutex<Option<Channel>>,
    closed: AtomicBool,
    authorized: AtomicBool,
    pub job: Mutex<Option<Arc<Job>>>,
}

impl Session {
    pub fn new(state: AppState, host: String, path: PathBuf, generation: u64) -> Self {
        let id = Uuid::new_v4();
        Self {
            id,
            selection: Arc::new(Selection {
                original: id,
                host,
                path,
                generation,
                epoch: state.auto_start_epoch.load(Ordering::Acquire),
                revision: OnceLock::new(),
                expired: AtomicBool::new(false),
            }),
            state,
            process: OnceLock::new(),
            client: Mutex::new(None),
            closed: AtomicBool::new(false),
            authorized: AtomicBool::new(false),
            job: Mutex::new(None),
        }
    }

    fn stop(&self) {
        self.closed.store(true, Ordering::Release);
        if let Some(process) = self.process.get() {
            process.stop();
        }
    }

    pub fn current(&self) -> Result<(), String> {
        if self.closed.load(Ordering::Acquire) || self.state.shutdown.load(Ordering::Acquire) {
            return Err(CLOSED.into());
        }
        let target = &self.selection;
        if target.expired.load(Ordering::Acquire)
            || !target.path.is_absolute()
            || self.state.config_generation.load(Ordering::Acquire) != target.generation
            || self.state.auto_start_epoch.load(Ordering::Acquire) != target.epoch
            || *self.state.config_path.lock().map_err(|_| STALE)? != target.path
        {
            return Err(self.expire());
        }
        Ok(())
    }

    fn expire(&self) -> String {
        self.selection.expired.store(true, Ordering::Release);
        self.stop();
        STALE.to_owned()
    }

    fn read_revision(&self) -> Result<String, String> {
        let target = &self.selection;
        // A failed read ends this connection. A different revision also revokes the page.
        let actual = sftp::revision(&target.path, &self.state.preferences_path)
            .inspect_err(|_| self.stop())?;
        if target.revision.get().is_some_and(|saved| *saved != actual) {
            return Err(self.expire());
        }
        Ok(actual)
    }

    pub fn verify(&self) -> Result<(), String> {
        self.current()?;
        if self.selection.revision.get().is_some() {
            self.read_revision()?;
        }
        Ok(())
    }

    pub fn connected(&self) -> bool {
        self.process.get().is_some_and(|p| p.running()) && !self.closed.load(Ordering::Acquire)
    }

    pub fn connect(&self) -> Result<Listing, ConnectError> {
        let mut slot = self.client.lock().map_err(|_| CLOSED.to_owned())?;
        if self.process.get().is_some() {
            return Err(ConnectError::Fatal("请勿重复连接".into()));
        }
        let (client, stage) = self.open()?;
        let mut channel = Channel {
            client,
            pending: Some(stage),
        };
        let first = self.read_directory(&mut channel, None);
        if let Err(reason) = &first
            && !self.connected()
        {
            return Err(reason.clone().into());
        }
        *slot = Some(channel);
        first.map_err(|directory| ConnectError::Directory { directory })
    }

    fn open(&self) -> Result<(Client, KnownHostsStage), String> {
        let (mut client, stage) = {
            let _operation = self.state.config_operation.lock().map_err(|_| STALE)?;
            self.current()?;
            let target = &self.selection;
            let _config = ConfigLock::acquire(&target.path).map_err(|e| e.to_string())?;
            let revision = self.read_revision()?;
            let (config, generation) = snapshot::read_and_track_config(&self.state, &target.path)?;
            if generation != target.generation {
                return Err(self.expire());
            }
            let (host, jump_host) = sftp::route(&config, &target.host)?;
            target.revision.get_or_init(|| revision);
            let known_hosts = known_hosts_path(&target.path);
            if let Some(dir) = known_hosts.parent() {
                fs::create_dir_all(dir).map_err(|_| "创建主机指纹目录失败")?;
            }
            let stage = KnownHostsStage::prepare(&known_hosts, config.settings.host_key_policy)?;
            let cmd = ConnectionSpec {
                settings: &config.settings,
                host,
                jump_host,
                known_hosts: Some(stage.path()),
            }
            .prepare_sftp_subsystem()
            .map_err(|e| e.to_string())?;
            self.verify()?;
            let seconds = u64::from(config.settings.connect_timeout_seconds) * 2 + 10;
            let client = Client::spawn(cmd, Duration::from_secs(seconds.clamp(30, 180)))
                .map_err(|e| format!("无法启动 SSH，请检查系统 OpenSSH 客户端（{e}）"))?;
            self.process.set(client.process()).map_err(|_| CLOSED)?;
            self.current()?;
            (client, stage)
        };
        // SSH login, SFTP negotiation and listing must not block tunnel configuration.
        client.initialize().map_err(|e| e.to_string())?;
        self.verify()?;
        Ok((client, stage))
    }

    fn publish_trust(&self, stage: &KnownHostsStage) -> Result<(), String> {
        let _operation = self.state.config_operation.lock().map_err(|_| STALE)?;
        let _config = ConfigLock::acquire(&self.selection.path).map_err(|e| e.to_string())?;
        self.verify()?;
        if !self.connected() {
            return Err(CLOSED.into());
        }
        stage.commit().map(|_| ())
    }

    fn read_directory(&self, channel: &mut Channel, path: Option<&str>) -> Result<Listing, String> {
        self.verify()?;
        let result = directory::remote(&mut channel.client, path);
        self.verify()?;
        let listing = result?;
        if let Some(stage) = channel.pending.as_ref() {
            if let Err(error) = self.publish_trust(stage) {
                self.stop();
                return Err(error);
            }
            channel.pending = None;
            self.authorized.store(true, Ordering::Release);
        }
        self.current()?;
        Ok(listing)
    }

    pub fn ready(&self) -> Result<(), String> {
        self.verify()?;
        if !self.connected() || !self.authorized.load(Ordering::Acquire) {
            return Err("请先打开可访问的远程目录".into());
        }
        Ok(())
    }

    pub fn list(&self, path: Option<&str>) -> Result<Listing, String> {
        let mut slot = self.client.lock().map_err(|_| CLOSED)?;
        self.read_directory(slot.as_mut().ok_or(CLOSED)?, path)
    }

    pub fn with_client<T>(&self, action: impl FnOnce(&mut Client) -> T) -> Result<T, String> {
        let mut slot = self.client.lock().map_err(|_| CLOSED)?;
        self.ready()?;
        let channel = slot.as_mut().ok_or(CLOSED)?;
        Ok(action(&mut channel.client))
    }

    pub fn remote<T>(
        &self,
        action: impl FnOnce(&mut Client) -> Result<T, String>,
    ) -> Result<T, String> {
        let value = self.with_client(action)??;
        self.current()?;
        Ok(value)
    }

    // Stable for a reconnect to this exact selection, never for another profile.
    pub fn scope(&self) -> Result<Sha256, String> {
        self.verify()?;
        let mut hasher = Sha256::new();
        let target = &self.selection;
        hasher.update(target.original.as_bytes());
        hasher.update(target.epoch.to_be_bytes());
        hasher.update(target.generation.to_be_bytes());
        for token in [
            target.host.as_str(),
            target.path.to_str().ok_or(STALE)?,
            target.revision.get().ok_or(STALE)?.as_str(),
        ] {
            hasher.update((token.len() as u64).to_be_bytes());
            hasher.update(token.as_bytes());
        }
        Ok(hasher)
    }
}
