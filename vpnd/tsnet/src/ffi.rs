//! The complete C ABI is defined in bridge.go. Rust never holds a Go pointer.
//! Each request transfers one sender to Go and receives exactly one callback.
//! Dropping a pending future drops the receiver. A late result (including
//! any newly opened socket) is then dropped by the callback.
#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io;
use std::num::NonZeroUsize;
use std::slice;

use tokio::sync::oneshot;

type Callback = unsafe extern "C" fn(*mut c_void, usize, *const u8, usize, *const u8, usize, c_int);

unsafe extern "C" {
  fn vpnd_tsnet_request(
    callback: Callback,
    state: *mut c_void,
    handle: usize,
    method: *const c_char,
    address: *const c_char,
    data: *const u8,
    size: c_int,
  );
  fn vpnd_tsnet_close(handle: usize);
}

pub(super) struct Handle(NonZeroUsize);

impl Drop for Handle {
  fn drop(&mut self) {
    // SAFETY: the unique owner of a live cgo.Handle closes it exactly once.
    unsafe { vpnd_tsnet_close(self.0.get()) };
  }
}

pub(super) struct Response {
  pub handle: Option<Handle>,
  pub address: String,
  pub data: Vec<u8>,
}

type Sender = oneshot::Sender<io::Result<Response>>;

unsafe extern "C" fn complete(
  state: *mut c_void,
  handle: usize,
  address: *const u8,
  address_len: usize,
  data: *const u8,
  size: usize,
  ok: c_int,
) {
  // SAFETY: request transferred this exact Box and Go invokes us once.
  let sender = unsafe { Box::from_raw(state.cast::<Sender>()) };
  let copy = |ptr: *const u8, len| {
    if len == 0 {
      return Vec::new();
    }
    // SAFETY: non-empty Go buffers are valid for the entire callback.
    unsafe { slice::from_raw_parts(ptr, len) }.to_vec()
  };
  if ok == 0 {
    let message = String::from_utf8_lossy(&copy(data, size)).into_owned();
    let _ = sender.send(Err(io::Error::other(message)));
    return;
  }
  let _ = sender.send(Ok(Response {
    handle: NonZeroUsize::new(handle).map(Handle),
    address: String::from_utf8_lossy(&copy(address, address_len)).into_owned(),
    data: copy(data, size),
  }));
}

pub(super) async fn request(
  handle: Option<&Handle>,
  method: &'static CStr,
  address: &str,
  data: &[u8],
) -> io::Result<Response> {
  let address = CString::new(address)?;
  let size = c_int::try_from(data.len()).map_err(io::Error::other)?;
  let (tx, rx): (Sender, _) = oneshot::channel();
  // SAFETY: Go looks up the live handle and copies both inputs synchronously.
  // Only the opaque Box pointer is retained until complete takes it back.
  unsafe {
    vpnd_tsnet_request(
      complete,
      Box::into_raw(Box::new(tx)).cast(),
      handle.map_or(0, |h| h.0.get()),
      method.as_ptr(),
      address.as_ptr(),
      if data.is_empty() {
        std::ptr::null()
      } else {
        data.as_ptr()
      },
      size,
    );
  }
  rx.await.map_err(io::Error::other)?
}
