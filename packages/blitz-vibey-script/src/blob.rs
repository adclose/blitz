//! The data that `blob:` URLs stand for

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request, RequestSource};
use blitz_traits::net::{
    ScriptCallback, ScriptRequest, SocketCallback, SocketRequest, SocketSender,
};
use url::{Origin, Url};

#[derive(Clone)]
pub(crate) struct Blob {
    pub bytes: Bytes,
    pub content_type: String,
    origin: Origin,
    /// The document that has created the URL, which works until that is closed
    doc_id: usize,
}

static BLOBS: LazyLock<Mutex<HashMap<String, Blob>>> = LazyLock::new(Mutex::default);

fn blobs() -> std::sync::MutexGuard<'static, HashMap<String, Blob>> {
    BLOBS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Create a URL, which nobody else can guess.
pub(crate) fn add(bytes: Vec<u8>, content_type: String, origin: &Origin, doc_id: usize) -> String {
    let url = format!("blob:{}/{}", origin.ascii_serialization(), random_uuid());
    let blob = Blob {
        bytes: bytes.into(),
        content_type,
        origin: origin.clone(),
        doc_id,
    };
    blobs().insert(url.clone(), blob);
    url
}

fn without_fragment(url: &Url) -> &str {
    let url = url.as_str();
    url.split_once('#').map_or(url, |(url, _)| url)
}

/// What a URL stands for, if the document at `origin` may use it
pub(crate) fn get(url: &Url, origin: Option<&Origin>) -> Option<Blob> {
    let blob = blobs().get(without_fragment(url)).cloned()?;
    origin
        .is_none_or(|origin| *origin == blob.origin)
        .then_some(blob)
}

pub(crate) fn remove(url: &str, origin: &Origin) {
    let mut blobs = blobs();
    let url = url.split_once('#').map_or(url, |(url, _)| url);
    if blobs.get(url).is_some_and(|blob| blob.origin == *origin) {
        blobs.remove(url);
    }
}

pub(crate) fn remove_all_of(doc_id: usize) {
    blobs().retain(|_, blob| blob.doc_id != doc_id);
}

pub(crate) fn random_bytes(bytes: &mut [u8]) -> Result<(), getrandom::Error> {
    getrandom::fill(bytes)
}

/// <https://www.rfc-editor.org/rfc/rfc9562#name-uuid-version-4>
pub(crate) fn random_uuid() -> String {
    let mut bytes = [0; 16];
    random_bytes(&mut bytes).expect("the system has random numbers");
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
    let [a, b, c, d, e] = [0..4, 4..6, 6..8, 8..10, 10..16].map(|range| hex(&bytes[range]));
    format!("{a}-{b}-{c}-{d}-{e}")
}

/// Loads `blob:` URLs, and everything else from another provider.
pub(crate) struct BlobProvider(pub Arc<dyn NetProvider>);

impl NetProvider for BlobProvider {
    fn fetch(&self, doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        if request.url.scheme() != "blob" {
            return self.0.fetch(doc_id, request, handler);
        }
        let origin = match &request.source {
            RequestSource::Document(origins) => origins.first(),
            RequestSource::Navigation(origin) => Some(origin),
            RequestSource::User => None,
        };
        let url = request.url.to_string();
        match get(&request.url, origin) {
            Some(blob) => handler.bytes(url, blob.bytes),
            None => handler.error(url, "there is no such blob".to_string()),
        }
    }

    fn fetch_for_script(&self, doc_id: usize, request: ScriptRequest, callback: ScriptCallback) {
        self.0.fetch_for_script(doc_id, request, callback);
    }

    fn open_socket(
        &self,
        doc_id: usize,
        request: SocketRequest,
        report: SocketCallback,
    ) -> Option<SocketSender> {
        self.0.open_socket(doc_id, request, report)
    }

    fn is_noop(&self) -> bool {
        self.0.is_noop()
    }
}
