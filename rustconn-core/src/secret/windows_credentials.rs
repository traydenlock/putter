//! The system keyring on Windows: the Credential Manager.
//!
//! It takes the place that the Secret Service has on Linux, under the same
//! type name, so a configuration file means the same on both systems. Each
//! field (username, password, domain) is a generic credential of its own,
//! named `rustconn/<connection>/<field>`.

use async_trait::async_trait;
use keyring::{Entry, Error};
use secrecy::SecretString;

use super::backend::{BackendAvailability, SecretBackend};
use crate::error::{SecretError, SecretResult};
use crate::models::Credentials;

/// Used as the prefix of each credential's name and as its user name.
const SERVICE: &str = "rustconn";

fn entry(service: &str, name: &str) -> Result<Entry, Error> {
    Entry::new_with_target(&format!("{service}/{name}"), service, name)
}

fn write(service: &str, name: &str, value: &str) -> SecretResult<()> {
    entry(service, name)
        .and_then(|e| e.set_password(value))
        .map_err(|e| SecretError::StoreFailed(format!("Credential Manager: {e}")))
}

fn read(service: &str, name: &str) -> SecretResult<Option<String>> {
    match entry(service, name).and_then(|e| e.get_password()) {
        Ok(value) => Ok(Some(value).filter(|v| !v.is_empty())),
        Err(Error::NoEntry) => Ok(None),
        Err(e) => Err(SecretError::RetrieveFailed(format!(
            "Credential Manager: {e}"
        ))),
    }
}

fn remove(service: &str, name: &str) -> SecretResult<()> {
    match entry(service, name).and_then(|e| e.delete_credential()) {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(SecretError::DeleteFailed(format!(
            "Credential Manager: {e}"
        ))),
    }
}

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> SecretResult<T> + Send + 'static,
) -> SecretResult<T> {
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|e| SecretError::LibSecret(format!("Credential Manager task failed: {e}")))?
}

/// Stores a value that is not a connection's credential, such as a token.
pub(super) async fn store_key(key: &str, value: &str) -> SecretResult<()> {
    let key = format!("key/{key}");
    let value = zeroize::Zeroizing::new(value.to_owned());
    blocking(move || write(SERVICE, &key, &value)).await
}

/// Reads what [`store_key`] stored.
pub(super) async fn lookup_key(key: &str) -> SecretResult<Option<String>> {
    let key = format!("key/{key}");
    blocking(move || read(SERVICE, &key)).await
}

/// Deletes what [`store_key`] stored.
pub(super) async fn clear_key(key: &str) -> SecretResult<()> {
    let key = format!("key/{key}");
    blocking(move || remove(SERVICE, &key)).await
}

/// Credentials in the Windows Credential Manager.
#[derive(Debug)]
pub struct LibSecretBackend {
    service: String,
}

impl LibSecretBackend {
    /// A backend whose credentials start with `application_id`.
    #[must_use]
    pub fn new(application_id: impl Into<String>) -> Self {
        Self {
            service: application_id.into(),
        }
    }

    /// The backend under the application's usual name.
    #[must_use]
    pub fn default_app() -> Self {
        Self::new(SERVICE)
    }
}

#[async_trait]
impl SecretBackend for LibSecretBackend {
    async fn store(&self, connection_id: &str, credentials: &Credentials) -> SecretResult<()> {
        let (service, id, c) = (
            self.service.clone(),
            connection_id.to_owned(),
            credentials.clone(),
        );
        blocking(move || {
            if let Some(username) = &c.username {
                write(&service, &format!("{id}/username"), username)?;
            }
            if let Some(password) = c.expose_password() {
                write(&service, &format!("{id}/password"), password)?;
            }
            if let Some(domain) = &c.domain {
                write(&service, &format!("{id}/domain"), domain)?;
            }
            Ok(())
        })
        .await
    }

    async fn has_password(&self, connection_id: &str) -> SecretResult<Option<bool>> {
        let (service, name) = (self.service.clone(), format!("{connection_id}/password"));
        blocking(move || {
            Ok(Some(
                read(&service, &name)?.map(SecretString::from).is_some(),
            ))
        })
        .await
    }

    async fn retrieve(&self, connection_id: &str) -> SecretResult<Option<Credentials>> {
        let (service, id) = (self.service.clone(), connection_id.to_owned());
        blocking(move || {
            let username = read(&service, &format!("{id}/username"))?;
            let domain = read(&service, &format!("{id}/domain"))?;
            let password = read(&service, &format!("{id}/password"))?.map(SecretString::from);
            if username.is_none() && password.is_none() && domain.is_none() {
                return Ok(None);
            }
            Ok(Some(Credentials {
                username,
                password,
                domain,
            }))
        })
        .await
    }

    async fn delete(&self, connection_id: &str) -> SecretResult<()> {
        let (service, id) = (self.service.clone(), connection_id.to_owned());
        blocking(move || {
            for field in ["username", "password", "domain"] {
                remove(&service, &format!("{id}/{field}"))?;
            }
            Ok(())
        })
        .await
    }

    async fn is_available(&self) -> bool {
        true
    }

    async fn availability(&self) -> BackendAvailability {
        BackendAvailability::Available
    }

    fn backend_id(&self) -> &'static str {
        "libsecret"
    }

    fn display_name(&self) -> &'static str {
        "Windows Credential Manager"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs against the real Credential Manager, under a name of its own.
    #[tokio::test]
    async fn credentials_round_trip() {
        let backend = LibSecretBackend::new(format!("putter-test-{}", std::process::id()));
        let id = "RustConn/Prod/DB/db (ssh)";
        assert!(backend.retrieve(id).await.expect("read").is_none());
        let sent = Credentials {
            username: Some("ann".into()),
            password: Some(SecretString::from("pä$$ word".to_owned())),
            domain: None,
        };
        backend.store(id, &sent).await.expect("store");
        assert_eq!(backend.has_password(id).await.expect("has"), Some(true));
        let got = backend.retrieve(id).await.expect("read").expect("there");
        assert_eq!(got.username.as_deref(), Some("ann"));
        assert_eq!(got.expose_password(), Some("pä$$ word"));
        assert_eq!(got.domain, None);
        backend.delete(id).await.expect("delete");
        assert!(backend.retrieve(id).await.expect("read").is_none());
    }
}
