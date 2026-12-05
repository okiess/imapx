//! imapx - library crate shared by the `imapx` and `smtpx` binaries.
//!
//! Only the modules both CLIs need live here: configuration, credential
//! resolution and error mapping. The IMAP- and SMTP-specific logic stays in the
//! respective binaries.

pub mod config;
pub mod credentials;
pub mod error;
