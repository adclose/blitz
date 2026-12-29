//! Synchronous fetching of external script sources (`<script src="...">`)

use blitz_dom::encoding::{Encoding, decode_text};
use std::fmt;

use url::Url;

#[derive(Debug)]
pub enum FetchError {
    UnsupportedScheme(String),
    /// The requesting document is not allowed to load this URL
    /// (see [`document_may_load`])
    Forbidden(Url),
    Io(std::io::Error),
    InvalidData(String),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedScheme(scheme) => {
                write!(f, "unsupported URL scheme for script: {scheme}")
            }
            Self::Forbidden(url) => write!(f, "not allowed to load {url} from this document"),
            Self::Io(error) => write!(f, "IO error fetching script: {error}"),
            Self::InvalidData(msg) => write!(f, "invalid script data: {msg}"),
        }
    }
}

impl std::error::Error for FetchError {}

/// Trait for synchronously fetching external script sources.
///
/// Scripts are fetched synchronously because the HTML spec requires classic
/// scripts to execute in document order, blocking parsing.
pub trait ScriptFetcher: 'static {
    fn fetch(&self, url: &Url) -> Result<String, FetchError>;

    /// Like [`fetch`](Self::fetch), for a script that is in the encoding `fallback` unless its
    /// response says something else
    fn fetch_text(&self, url: &Url, fallback: &'static Encoding) -> Result<String, FetchError> {
        let _ = fallback;
        self.fetch(url)
    }

    /// Like [`fetch`](Self::fetch), for data that may not be text
    fn fetch_bytes(&self, url: &Url) -> Result<Vec<u8>, FetchError> {
        self.fetch(url).map(String::into_bytes)
    }

    /// The bytes of what [`fetch_text`](Self::fetch_text) returns, if that hasn't kept them
    fn bytes_of_text(&self, _url: &Url) -> Option<Vec<u8>> {
        None
    }

    /// A fetcher for a worker, which runs on another thread. By default, workers use the
    /// [`DefaultScriptFetcher`].
    fn for_worker(&self) -> Option<Box<dyn ScriptFetcher + Send>> {
        None
    }
}

/// Load a script that has to match an `integrity` attribute.
pub(crate) fn fetch_checked(
    fetcher: &dyn ScriptFetcher,
    url: &Url,
    fallback: &'static Encoding,
    integrity: Option<&str>,
) -> Result<String, FetchError> {
    let text = fetcher.fetch_text(url, fallback)?;
    if let Some(integrity) = integrity {
        let bytes = fetcher.bytes_of_text(url);
        let bytes = bytes.as_deref().unwrap_or(text.as_bytes());
        if !blitz_dom::csp::matches_integrity(integrity, bytes) {
            let error = "it doesn't match its integrity attribute";
            return Err(FetchError::InvalidData(error.to_string()));
        }
    }
    Ok(text)
}

/// Whether a document at `document_url` may load `url` (via `<script src>`,
/// `import` or `fetch()`). `file:` URLs may only be loaded by `file:` documents,
/// so that remote pages cannot read local files.
pub fn document_may_load(document_url: Option<&Url>, url: &Url) -> bool {
    url.scheme() != "file"
        || document_url.is_some_and(|document_url| document_url.scheme() == "file")
}

/// The default [`ScriptFetcher`]: supports `file:` and `data:` URLs.
pub struct DefaultScriptFetcher;

impl ScriptFetcher for DefaultScriptFetcher {
    fn fetch(&self, url: &Url) -> Result<String, FetchError> {
        String::from_utf8(self.fetch_bytes(url)?)
            .map_err(|err| FetchError::InvalidData(format!("{err:?}")))
    }

    fn fetch_text(&self, url: &Url, fallback: &'static Encoding) -> Result<String, FetchError> {
        let bytes = self.fetch_bytes(url)?;
        Ok(decode_text(&bytes, None, fallback).into_owned())
    }

    fn fetch_bytes(&self, url: &Url) -> Result<Vec<u8>, FetchError> {
        match url.scheme() {
            "file" => {
                let path = url
                    .to_file_path()
                    .map_err(|_| FetchError::InvalidData(format!("invalid file URL: {url}")))?;
                std::fs::read(path).map_err(FetchError::Io)
            }
            "data" => {
                let data_url = data_url::DataUrl::process(url.as_str())
                    .map_err(|err| FetchError::InvalidData(format!("{err:?}")))?;
                let (bytes, _) = data_url
                    .decode_to_vec()
                    .map_err(|err| FetchError::InvalidData(format!("{err:?}")))?;
                Ok(bytes)
            }
            scheme => Err(FetchError::UnsupportedScheme(scheme.to_string())),
        }
    }
}
