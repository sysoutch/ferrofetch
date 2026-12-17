//! Settings and logins changed while the engine runs: saved, announced, and applied live
//! (limits, speed limit, retries, proxies).

use std::sync::Arc;

use ferrofetch_shared::{
    next_revision, normalize_settings, stale_proxy_passwords, EngineEvent, LinkId, LinkState, Notice, Settings,
    VideoSettings, SETTINGS_CHANGED_MEANWHILE,
};
use ferrofetch_shared::links::media_part;
use url::Url;

use super::actor::{Actor, Intent};
use super::secrets_watch::PROBE_KEY;
use crate::error::EngineError;
use crate::plugins::tool_media::tool_run_outdated;
use crate::storage::{proxy_key, remove_login, save_settings, set_login};

/// What `set_proxy_password` answers for a proxy that has no host.
const NO_PROXY_HOST: &str = "A proxy password needs the proxy's host: enter the host first.";

impl Actor {
    /// Saves `new` if it is based on the current revision (see `Settings::revision`);
    /// the login list is kept as it is, since only `set_login` and `remove_login` change it.
    /// Values out of range are brought into range first (`normalize_settings`); a
    /// download folder that is not a full path keeps the current one. Stored proxy
    /// passwords that no entry uses after the update (`stale_proxy_passwords`: a proxy
    /// removed, an address edited) are deleted as part of applying it, so a refused or
    /// failed update deletes nothing; a deletion that fails leaves the update in force
    /// and says which address is left in the credential store.
    pub(super) async fn update_settings(&mut self, mut new: Settings) -> Result<(), EngineError> {
        if new.revision != self.settings.revision {
            return Err(EngineError(SETTINGS_CHANGED_MEANWHILE.into()));
        }
        normalize_settings(&mut new);
        if new.general.download_dir.is_empty() {
            new.general.download_dir.clone_from(&self.settings.general.download_dir);
        }
        new.login_hosts = self.settings.login_hosts.clone();
        new.revision = next_revision(self.settings.revision);
        let connection_changed = new.connection != self.settings.connection;
        let stale = stale_proxy_passwords(&self.settings.connection.proxies, &new.connection.proxies);
        let check_limits = (new.grabber.check_parallel, new.grabber.check_per_host);
        if check_limits != (self.settings.grabber.check_parallel, self.settings.grabber.check_per_host) {
            // Resized in place: every check and deep scan page fetch, running or
            // waiting, shares this one checker's places, so the new limits hold for all
            // of them once the work already running when they changed has ended.
            let (parallel, per_host) = check_limits;
            self.grabber.checker.set_limits(parallel as usize, per_host as usize);
        }
        let old = std::mem::replace(&mut self.settings, Arc::new(new));
        // Plugins see the change before anything below schedules or checks a link.
        self.settings_to_plugins(&old.video);
        // A password goes only once the settings without its entry are on disk: if the
        // file could not be written, a restart would bring the entry back, and its
        // password must still be there (the failed write is already a warning).
        if self.save_settings_file().await {
            self.delete_proxy_passwords(stale).await;
        }
        if connection_changed {
            let (clients, secrets) = (self.clients.clone(), self.secrets.clone());
            let connection = self.settings.connection.clone();
            // Proxy passwords come from the credential store, which may block.
            let rebuilt =
                tokio::task::spawn_blocking(move || clients.replace(&connection, secrets.as_ref())).await;
            match rebuilt {
                Ok(Ok(())) => {}
                Ok(Err(e)) => self.warn(format!("The connection settings could not be applied: {e}")),
                Err(e) => self.warn(format!("The connection settings could not be applied: {e}")),
            }
        }
        self.apply_speed_limit();
        self.emit(EngineEvent::SettingsChanged(Box::new((*self.settings).clone())));
        // Raised limits start more transfers now; lowered ones let running ones finish.
        self.schedule();
        Ok(())
    }

    /// Hands the current settings to the plugins, after every change of them. A video
    /// download running under the old settings that the new ones no longer allow (video
    /// sites switched off, its host taken off the list, another tool) is ended now, with
    /// its whole process tree, and queued again: its next start fails with the reason,
    /// or runs the new tool. Otherwise it would run on until it ends by itself, maybe
    /// for hours after the user switched video sites off. HTTP downloads are untouched.
    pub(super) fn settings_to_plugins(&mut self, old_video: &VideoSettings) {
        self.registry.settings_changed(&self.settings);
        if *old_video == self.settings.video {
            return;
        }
        let outdated: Vec<LinkId> = self
            .running
            .keys()
            .copied()
            .filter(|id| {
                let url = self.model.link(*id).and_then(|l| Url::parse(&l.url).ok());
                // Only the video plugin's parts run the tool; nothing else is touched.
                url.is_some_and(|url| {
                    media_part(&url).is_some() && tool_run_outdated(old_video, &self.settings.video, &url)
                })
            })
            .collect();
        self.stop_runs(&outdated, Intent::Requeue, LinkState::Queued);
    }

    /// Deletes the stored passwords of proxy addresses no entry uses any more, off the
    /// runtime (the credential store may block). Each one that cannot be deleted is a
    /// warning naming its address.
    async fn delete_proxy_passwords(&mut self, stale: Vec<ferrofetch_shared::ProxyAddress>) {
        if stale.is_empty() {
            return;
        }
        let secrets = self.secrets.clone();
        let failed = tokio::task::spawn_blocking(move || {
            stale
                .into_iter()
                .filter(|address| secrets.delete(&proxy_key(&address.host, address.port)).is_err())
                .collect::<Vec<_>>()
        })
        .await;
        let failed = match failed {
            Ok(failed) => failed.into_iter().map(|a| a.to_string()).collect(),
            Err(e) => vec![e.to_string()],
        };
        for address in failed {
            let text = format!(
                "The stored password of the proxy {address} could not be deleted; it stays in the credential store."
            );
            self.warn(text.clone());
            self.emit(EngineEvent::Notice(Notice::Warning { text }));
        }
    }

    /// An error (naming the entry, never the password) when the credential store refuses
    /// the password; the settings are then unchanged.
    pub(super) async fn set_login(&mut self, host: String, user: String, password: String) -> Result<(), EngineError> {
        self.change_logins(move |s, secrets| set_login(s, secrets, &host, &user, &password)).await
    }

    /// An error when the credential store refuses the delete; the settings are then unchanged.
    pub(super) async fn remove_login(&mut self, host: String) -> Result<(), EngineError> {
        self.change_logins(move |s, secrets| remove_login(s, secrets, &host)).await
    }

    /// Runs a login change against a copy of the settings off the runtime (the credential
    /// store may block); only a change that worked replaces the settings. A failure is the
    /// caller's to report: it changed nothing.
    async fn change_logins(
        &mut self,
        change: impl FnOnce(&mut Settings, &dyn crate::storage::SecretStore) -> crate::storage::Result<()>
            + Send
            + 'static,
    ) -> Result<(), EngineError> {
        let mut settings = (*self.settings).clone();
        let secrets = self.secrets.clone();
        let result = tokio::task::spawn_blocking(move || {
            change(&mut settings, secrets.as_ref()).map(|()| settings)
        })
        .await;
        match result {
            Ok(Ok(mut settings)) => {
                settings.revision = next_revision(self.settings.revision);
                let old = std::mem::replace(&mut self.settings, Arc::new(settings));
                self.settings_to_plugins(&old.video);
                self.save_settings_file().await;
                self.emit(EngineEvent::SettingsChanged(Box::new((*self.settings).clone())));
                Ok(())
            }
            // The store's error names the entry (the host), never the password.
            Ok(Err(e)) => Err(EngineError(format!("The login could not be changed: {e}"))),
            Err(e) => Err(EngineError(format!("The login could not be changed: {e}"))),
        }
    }

    /// Stores or deletes a proxy's password off the runtime (the credential store may
    /// block), then sets the proxies up again so the next transfer uses it. The key is
    /// the proxy's address as the clients look it up (`proxy_key`). A refused write or
    /// delete is an error for the caller, naming the entry, never the password.
    pub(super) async fn set_proxy_password(&mut self, host: String, port: u16, password: Option<String>) -> Result<(), EngineError> {
        // A password is kept under its proxy's address; without a host there is none,
        // and the entry would sit in the password store under a key nothing reads.
        if host.trim().is_empty() {
            return Err(EngineError(NO_PROXY_HOST.into()));
        }
        let (clients, secrets) = (self.clients.clone(), self.secrets.clone());
        let connection = self.settings.connection.clone();
        let storing = password.is_some();
        let result = tokio::task::spawn_blocking(move || {
            let key = proxy_key(&host, port);
            let stored = match &password {
                Some(password) => secrets.set(&key, password),
                None => secrets.delete(&key),
            };
            // The store's error names the entry, never the password.
            stored.map_err(|e| ProxySecretError::Store(e.to_string()))?;
            clients.replace(&connection, secrets.as_ref()).map_err(ProxySecretError::Refresh)
        })
        .await;
        // Two different outcomes: nothing changed, or the store changed and only the
        // proxies in use could not be set up again.
        match (result, storing) {
            (Ok(Ok(())), _) => Ok(()),
            (Ok(Err(ProxySecretError::Store(e))), true) => {
                Err(EngineError(format!("The proxy password was not stored: {e}")))
            }
            (Ok(Err(ProxySecretError::Store(e))), false) => {
                Err(EngineError(format!("The stored proxy password was not removed: {e}")))
            }
            (Ok(Err(ProxySecretError::Refresh(e))), true) => Err(EngineError(format!(
                "The proxy password was stored, but the connection settings could not be refreshed: {e}"
            ))),
            (Ok(Err(ProxySecretError::Refresh(e))), false) => Err(EngineError(format!(
                "The stored proxy password was removed, but the connection settings could not be refreshed: {e}"
            ))),
            (Err(e), _) => Err(EngineError(format!("The proxy password could not be changed: {e}"))),
        }
    }

    /// Reads the password store once, off the engine task, so its state is known before
    /// anything needs a password. The store the engine holds reports by itself
    /// (`WatchedSecrets`); nothing is done with the answer here.
    pub(super) fn probe_secret_store(&self) {
        let secrets = self.secrets.clone();
        self.spawn(async move {
            let _ = tokio::task::spawn_blocking(move || secrets.read(PROBE_KEY)).await;
        });
    }

    /// The password store stopped answering, or answers again. Told once per change:
    /// a warning when it goes (kept in the snapshot while it lasts, for the settings
    /// pages and a window opened later), and the plain fact both ways.
    pub(super) fn on_secret_store(&mut self, problem: Option<String>) {
        let available = problem.is_none();
        if available == self.secret_store_problem.is_none() {
            return;
        }
        self.secret_store_problem = problem.map(|e| {
            format!(
                "Your system's password store cannot be reached, so saved logins and proxy passwords \
                 are not used and new ones cannot be saved: {e}"
            )
        });
        if let Some(text) = self.secret_store_problem.clone() {
            self.emit(EngineEvent::Notice(Notice::Warning { text }));
        }
        self.emit(EngineEvent::SecretStoreChanged { available });
    }

    /// Writes the settings file; a failure is a warning. Returns whether it was written.
    pub(super) async fn save_settings_file(&mut self) -> bool {
        let (dir, settings) = (self.data_dir.clone(), self.settings.clone());
        let saved = tokio::task::spawn_blocking(move || save_settings(&dir, &settings)).await;
        match saved {
            Ok(Ok(())) => true,
            Ok(Err(e)) => {
                self.warn(e.to_string());
                false
            }
            Err(e) => {
                self.warn(format!("The settings could not be saved: {e}"));
                false
            }
        }
    }
}

/// Where a proxy password change stopped.
enum ProxySecretError {
    /// The credential store refused it: nothing changed.
    Store(String),
    /// Stored (or removed), but the proxies could not be set up again.
    Refresh(String),
}
