//! An empty replacement for the crate `webpki-roots`.
//!
//! `mysql_async` requires `webpki-roots` for TLS. The original contains the
//! certificates of Mozilla under a license that Yorozu does not accept.
//! `yorozu_core` passes the certificates of macOS to `mysql_async` instead.

#![no_std]
#![forbid(unsafe_code)]

use rustls_pki_types::TrustAnchor;

/// The certificate authorities that a client trusts without a configuration.
pub const TLS_SERVER_ROOTS: &[TrustAnchor<'static>] = &[];
