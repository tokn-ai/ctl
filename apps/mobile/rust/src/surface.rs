//! Native surfaces belong to the embedding. Replacing a surface joins its
//! worker before the platform releases it. Paused views retain one frame.
#![cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]

use ctmux_renderer::{Display, Grid, Viewport, wgpu};
use std::{
  collections::HashMap,
  sync::{
    Arc, LazyLock, Mutex, Weak,
    atomic::{AtomicU32, Ordering},
  },
  thread::JoinHandle,
};
use tokio::sync::watch;

pub struct Picture {
  pub view: Viewport,
  pub grid: Grid,
}

type Registry = HashMap<u32, Weak<Output>>;
static OUTPUTS: LazyLock<Mutex<Registry>> = LazyLock::new(Mutex::default);
static NEXT: AtomicU32 = AtomicU32::new(1);

struct Worker {
  stop: watch::Sender<()>,
  thread: JoinHandle<()>,
}

impl Worker {
  fn finish(self) {
    self.stop.send_replace(());
    let _ = self.thread.join();
  }
}

pub struct Output {
  pub id: u32,
  frame: watch::Sender<Option<Arc<Picture>>>,
  errors: watch::Sender<Option<String>>,
  worker: Mutex<Option<Worker>>,
}

impl Output {
  pub fn register(errors: watch::Sender<Option<String>>) -> Arc<Self> {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let output = Arc::new(Self {
      id,
      frame: watch::channel(None).0,
      errors,
      worker: Mutex::default(),
    });
    OUTPUTS.lock().unwrap().insert(id, Arc::downgrade(&output));
    output
  }

  pub fn publish(&self, picture: Picture) {
    self.frame.send_if_modified(|last| {
      if last
        .as_ref()
        .is_some_and(|p| p.view == picture.view && p.grid == picture.grid)
      {
        return false;
      }
      *last = Some(Arc::new(picture));
      true
    });
  }

  fn get(id: u32) -> Option<Arc<Self>> {
    OUTPUTS.lock().ok()?.get(&id)?.upgrade()
  }

  fn unbind(&self) {
    if let Some(worker) = self.worker.lock().unwrap().take() {
      worker.finish();
    }
  }

  fn bind(
    &self,
    create: impl FnOnce() -> Result<(wgpu::Instance, wgpu::Surface<'static>), String> + Send + 'static,
  ) -> bool {
    let mut worker = self.worker.lock().unwrap();
    if let Some(old) = worker.take() {
      old.finish();
    }
    // A render error belongs only to its surface. Joining the old worker
    // first prevents it from overwriting the status of the new surface.
    self.errors.send_if_modified(|error| error.take().is_some());
    let (stop, mut quit) = watch::channel(());
    let frames = self.frame.subscribe();
    let errors = self.errors.clone();
    let thread = std::thread::Builder::new()
      .name("ctmux-render".into())
      .spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
          let (instance, surface) = create()?;
          pollster::block_on(render(instance, surface, frames, &mut quit))
        }))
        .unwrap_or_else(|_| Err("GPU rendering failed".into()));
        if let Err(message) = result
          && !quit.has_changed().unwrap_or(true)
        {
          errors.send_replace(Some(message));
        }
      });
    if let Ok(thread) = thread {
      *worker = Some(Worker { stop, thread });
      true
    } else {
      false
    }
  }
}

impl Drop for Output {
  fn drop(&mut self) {
    OUTPUTS.lock().unwrap().remove(&self.id);
    self.unbind();
  }
}

async fn render(
  instance: wgpu::Instance,
  surface: wgpu::Surface<'static>,
  mut frames: watch::Receiver<Option<Arc<Picture>>>,
  quit: &mut watch::Receiver<()>,
) -> Result<(), String> {
  let mut display = None;
  let mut surface = Some(surface);
  loop {
    let frame = frames.borrow_and_update().clone();
    if let Some(frame) = frame {
      if let Some(surface) = surface.take() {
        display =
          Some(Display::new(&instance, surface, frame.view.width, frame.view.height).await?);
      }
      if let Some(display) = &mut display
        && !display.draw(frame.view, &frame.grid)?
      {
        if quit.has_changed().unwrap_or(true) {
          break;
        }
        std::thread::sleep(std::time::Duration::from_millis(32));
        continue;
      }
    }
    tokio::select! {
      _ = quit.changed() => break,
      event = frames.changed() => if event.is_err() { break; },
    }
  }
  Ok(())
}

#[cfg(target_os = "android")]
#[allow(unsafe_code)]
mod android {
  use super::{Output, wgpu};
  use jni_sys::{JNIEnv, jint, jobject};
  use ndk::native_window::NativeWindow;
  use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
  };

  struct Window(NativeWindow);
  impl HasWindowHandle for Window {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
      self.0.window_handle()
    }
  }
  impl HasDisplayHandle for Window {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
      Ok(DisplayHandle::android())
    }
  }

  #[unsafe(no_mangle)]
  extern "system" fn Java_ai_tokn_ctl_1mobile_MainActivity_nativeSurface(
    env: *mut JNIEnv,
    _activity: jobject,
    id: jint,
    surface: jobject,
  ) -> jni_sys::jboolean {
    let Some(output) = Output::get(id.cast_unsigned()) else {
      return 0;
    };
    if surface.is_null() {
      output.unbind();
      return 1;
    }
    // SAFETY: JNI supplies the current thread's environment and a live
    // android.view.Surface. NativeWindow acquires its own reference here.
    let Some(window) = (unsafe { NativeWindow::from_surface(env, surface) }) else {
      return 0;
    };
    u8::from(output.bind(move || {
      // The Android emulator's Vulkan driver crashes while naming descriptor
      // sets with VK_EXT_debug_utils. Keep validation on without debug labels.
      let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
      descriptor.flags.remove(wgpu::InstanceFlags::DEBUG);
      let instance = wgpu::Instance::new(descriptor);
      let surface = instance
        .create_surface(Window(window))
        .map_err(|e| e.to_string())?;
      Ok((instance, surface))
    }))
  }
}

#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod ios {
  use super::{Output, wgpu};

  #[unsafe(no_mangle)]
  extern "C" fn ctl_mobile_layer(id: u32, layer: *mut std::ffi::c_void) -> bool {
    let Some(output) = Output::get(id) else {
      return false;
    };
    if layer.is_null() {
      output.unbind();
      return true;
    }
    output.unbind();
    let instance = wgpu::Instance::default();
    // SAFETY: the Swift platform view calls on the main thread with its live
    // CAMetalLayer and unbinds synchronously before releasing that layer.
    let surface = unsafe {
      instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))
    };
    let Ok(surface) = surface else {
      return false;
    };
    output.bind(move || Ok((instance, surface)))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::{sync::mpsc, time::Duration};
  use tokio::time::timeout;

  #[tokio::test]
  async fn replacing_a_failed_surface_discards_only_the_old_error() {
    let (errors, mut status) = watch::channel(None);
    let output = Output::register(errors);
    let limit = Duration::from_secs(5);
    assert!(output.bind(|| Err("lost".into())));
    timeout(limit, status.changed()).await.unwrap().unwrap();
    assert_eq!(status.borrow().as_deref(), Some("lost"));

    // Hold the next worker at creation so we can inspect its initial state
    // without needing a GPU on the test host.
    let (release, wait) = mpsc::channel();
    assert!(output.bind(move || {
      let _ = wait.recv_timeout(limit);
      Err("unavailable".into())
    }));
    assert!(status.borrow_and_update().is_none());
    release.send(()).unwrap();
    timeout(limit, status.changed()).await.unwrap().unwrap();
    assert_eq!(status.borrow().as_deref(), Some("unavailable"));
    output.unbind();
  }
}
