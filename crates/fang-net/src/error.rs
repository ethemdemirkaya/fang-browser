//! Why a request failed, in a form that the interface can explain.

use std::fmt;
use std::io;

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The address cannot be loaded: no host, or a port that browsers never use.
    Address(&'static str),
    /// The address, or a redirect, does not use http or https.
    Scheme(String),
    /// The caller gave a method or header that must not be sent.
    BadRequest(String),
    /// The host name was not found.
    Dns(String),
    /// The server did not accept a connection.
    Connect(String),
    /// The server could not prove who it is.
    Certificate(CertificateProblem),
    /// Any other TLS failure while connecting. Nothing of the request was sent.
    Tls(String),
    Timeout,
    /// The body is larger than the limit in bytes.
    TooLarge(u64),
    TooManyRedirects,
    /// A secure page asked for something over plain http.
    MixedContent,
    /// A secure server wanted a form to be repeated over plain http.
    InsecureForm,
    /// The guard of the client refused this address.
    Blocked,
    /// The guard only allows secure connections here.
    Insecure,
    Cancelled,
    /// The server broke the rules of HTTP.
    Protocol(String),
    /// The connection broke.
    Io(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CertificateProblem {
    Expired,
    NotYetValid,
    WrongHost,
    UnknownIssuer,
    Revoked,
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Address(why) => write!(f, "The address cannot be opened: {why}"),
            Self::Scheme(scheme) => write!(
                f,
                "Addresses that start with {scheme}: are not allowed here"
            ),
            Self::BadRequest(why) => write!(f, "The request is not valid: {why}"),
            Self::Dns(host) => write!(f, "The server {host} was not found"),
            Self::Connect(why) => write!(f, "The server did not accept a connection: {why}"),
            Self::Certificate(problem) => write!(f, "The connection is not safe: {problem}"),
            Self::Tls(why) => write!(f, "A secure connection could not be made: {why}"),
            Self::Timeout => f.write_str("The server took too long to answer"),
            Self::TooLarge(limit) => write!(f, "The file is larger than {} MB", limit >> 20),
            Self::TooManyRedirects => f.write_str("The server redirected too many times"),
            Self::MixedContent => f.write_str("A secure page asked for an insecure file"),
            Self::InsecureForm => {
                f.write_str("The server wanted to send the form on without protection")
            }
            Self::Blocked => f.write_str("The request was blocked"),
            Self::Insecure => f.write_str("The site has no secure connection"),
            Self::Cancelled => f.write_str("Loading was stopped"),
            Self::Protocol(why) => write!(f, "The server sent a broken answer: {why}"),
            Self::Io(why) => write!(f, "The connection broke: {why}"),
        }
    }
}

impl fmt::Display for CertificateProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Expired => "the certificate has expired",
            Self::NotYetValid => {
                "the certificate is not valid yet; check the clock of this computer"
            }
            Self::WrongHost => "the certificate belongs to another site",
            Self::UnknownIssuer => "the certificate comes from an unknown issuer",
            Self::Revoked => "the certificate was revoked",
            Self::Other(why) => why,
        })
    }
}

impl std::error::Error for Error {}

/// Our own errors travel through `Read` implementations inside an `io::Error`.
impl From<Error> for io::Error {
    fn from(error: Error) -> Self {
        io::Error::other(error)
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        if let Some(inner) = error.get_ref() {
            if let Some(own) = inner.downcast_ref::<Error>() {
                return own.clone();
            }
            if let Some(tls) = inner.downcast_ref::<rustls::Error>() {
                return tls.clone().into();
            }
        }
        match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Self::Timeout,
            io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput => {
                Self::Protocol(error.to_string())
            }
            _ => Self::Io(error.to_string()),
        }
    }
}

impl From<rustls::Error> for Error {
    fn from(error: rustls::Error) -> Self {
        use CertificateProblem as Problem;
        use rustls::CertificateError as Cert;
        let rustls::Error::InvalidCertificate(certificate) = error else {
            return Self::Tls(error.to_string());
        };
        Self::Certificate(match certificate {
            Cert::Expired | Cert::ExpiredContext { .. } => Problem::Expired,
            Cert::NotValidYet | Cert::NotValidYetContext { .. } => Problem::NotYetValid,
            Cert::NotValidForName | Cert::NotValidForNameContext { .. } => Problem::WrongHost,
            Cert::UnknownIssuer => Problem::UnknownIssuer,
            Cert::Revoked => Problem::Revoked,
            other => Problem::Other(other.to_string()),
        })
    }
}
