//! Vista previa de la ventana. La ventana pide cada frame cuando ya mostró el
//! anterior: sin petición no se reduce ni se codifica nada, y nunca se acumulan
//! frames si la WebView va lenta.
use std::{
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Separación mínima entre frames: unos 15 por segundo con una fuente de 30.
pub(crate) const PREVIEW_INTERVAL: Duration = Duration::from_millis(60);

#[derive(Default)]
struct Slot {
    waiting: bool,
    frame: Option<Vec<u8>>,
}

pub struct Preview {
    /// La ventana está a la vista: cuenta como alguien mirando.
    visible: AtomicBool,
    slot: Mutex<Slot>,
    ready: Condvar,
}

impl Preview {
    pub fn new(visible: bool) -> Self {
        Self {
            visible: AtomicBool::new(visible),
            slot: Mutex::default(),
            ready: Condvar::new(),
        }
    }

    pub fn visible(&self) -> bool {
        self.visible.load(Ordering::Acquire)
    }

    /// Devuelve si cambió.
    pub fn set_visible(&self, visible: bool) -> bool {
        self.visible.swap(visible, Ordering::AcqRel) != visible
    }

    /// La ventana está a la vista y espera un frame.
    pub(crate) fn wanted(&self) -> bool {
        self.visible() && self.slot.lock().is_ok_and(|slot| slot.waiting)
    }

    pub(crate) fn publish(&self, jpeg: Vec<u8>) {
        if let Ok(mut slot) = self.slot.lock()
            && slot.waiting
        {
            slot.frame = Some(jpeg);
            self.ready.notify_all();
        }
    }

    /// Espera el siguiente JPEG, siempre posterior a la petición; `None` si no
    /// llega en `timeout`.
    pub(crate) fn next(&self, timeout: Duration) -> Option<Vec<u8>> {
        let mut slot = self.slot.lock().ok()?;
        slot.frame = None;
        slot.waiting = true;
        let (mut slot, _) = self
            .ready
            .wait_timeout_while(slot, timeout, |slot| slot.frame.is_none())
            .ok()?;
        slot.waiting = false;
        slot.frame.take()
    }
}

#[cfg(test)]
mod tests {
    use super::Preview;
    use std::{
        sync::Arc,
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn delivers_only_frames_published_after_the_request() {
        let preview = Arc::new(Preview::new(true));
        assert!(!preview.wanted());
        preview.publish(vec![1]);
        assert_eq!(preview.next(Duration::from_millis(20)), None);
        assert!(!preview.wanted());

        let waiting = Arc::clone(&preview);
        let request = thread::spawn(move || waiting.next(Duration::from_secs(5)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !preview.wanted() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        // Oculta, la petición pendiente no hace trabajar al compositor.
        assert!(preview.set_visible(false));
        assert!(!preview.wanted());
        assert!(preview.set_visible(true));
        assert!(!preview.set_visible(true));
        preview.publish(vec![2]);
        assert_eq!(request.join().unwrap(), Some(vec![2]));
        assert!(!preview.wanted());
    }
}
