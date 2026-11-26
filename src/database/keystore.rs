//! Platform secret storage: the macOS Keychain, or the Secret Service (GNOME Keyring,
//! KWallet) through the `secret-tool` command on Linux.

use crate::error::AppError;

#[cfg(target_os = "macos")]
pub use macos::{read_item, remove_item, write_item};

#[cfg(not(target_os = "macos"))]
pub use linux::{read_item, remove_item, write_item};

#[cfg(target_os = "macos")]
mod macos {
    use security_framework::base::Error as KeychainError;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    use super::AppError;
    use crate::constants::KEYCHAIN_ITEM_NOT_FOUND;

    pub fn read_item(service: &str, account: &str) -> Result<Option<Vec<u8>>, AppError> {
        match get_generic_password(service, account) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.code() == KEYCHAIN_ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(to_keychain_error(error)),
        }
    }

    pub fn write_item(service: &str, account: &str, bytes: &[u8]) -> Result<(), AppError> {
        set_generic_password(service, account, bytes).map_err(to_keychain_error)
    }

    pub fn remove_item(service: &str, account: &str) -> Result<(), AppError> {
        match delete_generic_password(service, account) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == KEYCHAIN_ITEM_NOT_FOUND => Ok(()),
            Err(error) => Err(to_keychain_error(error)),
        }
    }

    fn to_keychain_error(error: KeychainError) -> AppError {
        let detail = error
            .message()
            .unwrap_or_else(|| format!("error code {}", error.code()));
        AppError::Keychain(detail)
    }
}

#[cfg(not(target_os = "macos"))]
mod linux {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use super::AppError;

    const SECRET_TOOL: &str = "secret-tool";

    pub fn read_item(service: &str, account: &str) -> Result<Option<Vec<u8>>, AppError> {
        let output = Command::new(SECRET_TOOL)
            .args(["lookup", "service", service, "account", account])
            .output()
            .map_err(to_tool_error)?;
        // `secret-tool lookup` exits 1 with no output when nothing is stored.
        if output.status.success() && !output.stdout.is_empty() {
            return Ok(Some(output.stdout));
        }
        if output.stderr.is_empty() {
            return Ok(None);
        }
        Err(AppError::Keychain(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ))
    }

    pub fn write_item(service: &str, account: &str, bytes: &[u8]) -> Result<(), AppError> {
        let mut child = Command::new(SECRET_TOOL)
            .args([
                "store", "--label", service, "service", service, "account", account,
            ])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(to_tool_error)?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(bytes).map_err(to_tool_error)?;
        }
        let output = child.wait_with_output().map_err(to_tool_error)?;
        if output.status.success() {
            return Ok(());
        }
        Err(AppError::Keychain(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ))
    }

    pub fn remove_item(service: &str, account: &str) -> Result<(), AppError> {
        // Clearing an item that does not exist is fine, so the exit status is ignored.
        Command::new(SECRET_TOOL)
            .args(["clear", "service", service, "account", account])
            .output()
            .map_err(to_tool_error)?;
        Ok(())
    }

    fn to_tool_error(error: std::io::Error) -> AppError {
        AppError::Keychain(format!(
            "Could not run secret-tool (install libsecret and a keyring such as gnome-keyring): {error}"
        ))
    }
}
