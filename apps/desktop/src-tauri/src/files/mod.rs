mod directory;
mod job;
mod session;
mod transfer;

#[cfg(test)]
mod tests;

use std::{path::PathBuf, sync::Arc};

use serde::Serialize;
use tauri::State;
use uuid::Uuid;

use crate::runtime::AppState;
use directory::Listing;
use job::{Failure, Job, Progress};
pub(crate) use session::FileManager;
use session::{ConnectError, Session};
use transfer::Transfer;

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|_| "SFTP 后台任务异常".to_owned())?
}

#[tauri::command]
pub(crate) fn sftp_begin(
    state: State<'_, AppState>,
    manager: State<'_, FileManager>,
    id: String,
    expected_path: PathBuf,
    expected_generation: u64,
    expected_session: Option<Uuid>,
    expected_epoch: Option<u64>,
) -> Result<Uuid, ConnectError> {
    let session = Session::new(
        state.inner().clone(),
        id,
        expected_path,
        expected_generation,
    );
    manager
        .begin(session, expected_session, expected_epoch)
        .map_err(Into::into)
}

#[tauri::command]
pub(crate) async fn sftp_connect(
    manager: State<'_, FileManager>,
    session_id: Uuid,
) -> Result<Listing, ConnectError> {
    let session = manager.get(session_id)?;
    tauri::async_runtime::spawn_blocking(move || session.connect())
        .await
        .map_err(|_| ConnectError::Fatal("SFTP 后台任务异常".to_owned()))?
}

#[tauri::command]
pub(crate) async fn sftp_list(
    manager: State<'_, FileManager>,
    session_id: Option<Uuid>,
    remote: bool,
    path: Option<String>,
) -> Result<Listing, String> {
    // A dropped SSH connection must not prevent a read-only refresh of the
    // local destination. Remote requests still require a current session.
    let session = session_id.map(|id| manager.get(id)).transpose()?;
    blocking(move || match (remote, session) {
        (true, Some(session)) => session.list(path.as_deref()),
        (true, None) => Err(session::CLOSED.into()),
        (false, session) => {
            if let Some(session) = session {
                session.current()?;
            } else if path.is_none() {
                return Err(session::CLOSED.into());
            }
            directory::local(path.as_deref())
        }
    })
    .await
}

#[tauri::command]
pub(crate) async fn sftp_mkdir(
    manager: State<'_, FileManager>,
    session_id: Uuid,
    remote: bool,
    path: String,
    name: String,
) -> Result<(), String> {
    let session = manager.get(session_id)?;
    blocking(move || {
        directory::safe_name(&name)?;
        if remote {
            directory::remote_path(&path)?;
            session.remote(|client| {
                let dest = directory::child(&path, &name);
                directory::absent(client.lstat(&dest))?;
                client.mkdir(&dest).map_err(|e| e.to_string())
            })
        } else {
            let dir = directory::local_dir(Some(&path))?;
            session.ready()?;
            directory::mkdir_local(&dir.join(name))
        }
    })
    .await
}

#[tauri::command]
pub(crate) async fn sftp_transfer(
    manager: State<'_, FileManager>,
    session_id: Uuid,
    transfer: Transfer,
) -> Result<Progress, Failure> {
    execute(&manager, session_id, transfer, None).await
}

#[tauri::command]
pub(crate) async fn sftp_check_transfer(
    manager: State<'_, FileManager>,
    session_id: Uuid,
    transfer: Transfer,
    receipt: String,
    temporary: Option<String>,
) -> Result<Progress, Failure> {
    execute(&manager, session_id, transfer, Some((receipt, temporary))).await
}

// Only failures outside the client callback prove that no transfer was attempted.
// A check belongs to an earlier attempt and must keep its original receipt.
fn before_dispatch(message: String, checking: bool, disconnected: bool) -> Failure {
    if !disconnected {
        return Failure::from(message);
    }
    if checking {
        Failure::from(message).offline()
    } else {
        Failure::new("not_started", message).offline()
    }
}

async fn execute(
    manager: &FileManager,
    session_id: Uuid,
    transfer: Transfer,
    receipt: Option<(String, Option<String>)>,
) -> Result<Progress, Failure> {
    let checking = receipt.is_some();
    let session = manager
        .get(session_id)
        .map_err(|e| before_dispatch(e, checking, true))?;
    let job = Arc::new(Job::new(transfer.id));
    {
        let mut active = session.job.lock().map_err(|_| session::CLOSED)?;
        if active.is_some() {
            return Err("上一项仍在传输".into());
        }
        *active = Some(Arc::clone(&job));
    }
    let worker = Arc::clone(&session);
    let result = tauri::async_runtime::spawn_blocking(move || -> Result<Progress, Failure> {
        worker
            .with_client(|client| match receipt {
                Some((proof, temporary)) => {
                    transfer.reconcile(client, &job, &worker, &proof, temporary.as_deref())
                }
                None => transfer.run(client, &job, &worker),
            })
            .map_err(|e| before_dispatch(e, checking, !worker.connected()))??;
        Ok(job.progress()?)
    })
    .await
    .unwrap_or_else(|_| Err("SFTP 后台任务异常".into()));
    session.job.lock().map_err(|_| session::CLOSED)?.take();
    result.map_err(|error| {
        if session.connected() {
            error
        } else {
            error.offline()
        }
    })
}

#[derive(Serialize)]
pub(crate) struct Status {
    connected: bool,
    progress: Option<Progress>,
}

#[tauri::command]
pub(crate) fn sftp_status(
    manager: State<'_, FileManager>,
    session_id: Uuid,
) -> Result<Status, String> {
    let session = manager.get(session_id)?;
    let active = session.job.lock().map_err(|_| session::CLOSED)?;
    Ok(Status {
        connected: session.connected(),
        progress: active.as_ref().map(|job| job.progress()).transpose()?,
    })
}

#[tauri::command]
pub(crate) fn sftp_cancel(
    manager: State<'_, FileManager>,
    session_id: Uuid,
    job_id: Uuid,
) -> Result<bool, String> {
    let session = manager.get(session_id)?;
    let active = session.job.lock().map_err(|_| session::CLOSED)?;
    if let Some(job) = active.as_ref().filter(|job| job.id == job_id) {
        return Ok(job.cancel());
    }
    Ok(false)
}

#[tauri::command]
pub(crate) async fn sftp_close(
    manager: State<'_, FileManager>,
    session_id: Uuid,
) -> Result<(), String> {
    manager.close(Some(session_id));
    Ok(())
}
