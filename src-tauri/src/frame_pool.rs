use std::sync::Arc;

/// Conserva las asignaciones RGBA y presta sólo slots sin lectores externos.
/// No crece si un consumidor se retrasa ni copia con `Arc::make_mut`.
pub(crate) struct FramePool {
    slots: Vec<Arc<Vec<u8>>>,
    next: usize,
}

impl FramePool {
    pub(crate) fn new(count: usize, bytes: usize) -> Self {
        assert!(count > 0);
        Self {
            slots: (0..count).map(|_| Arc::new(vec![0; bytes])).collect(),
            next: 0,
        }
    }

    pub(crate) fn acquire(&mut self) -> Option<&mut Arc<Vec<u8>>> {
        for offset in 0..self.slots.len() {
            let index = (self.next + offset) % self.slots.len();
            // get_mut comprueba también referencias débiles. El único dueño
            // debe ser el pool antes de volver a escribir en el frame.
            if Arc::get_mut(&mut self.slots[index]).is_some() {
                self.next = (index + 1) % self.slots.len();
                return Some(&mut self.slots[index]);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn keeps_queued_and_in_use_frames_immutable_and_reuses_released_storage() {
        let mut pool = FramePool::new(2, 8);
        let (tx, rx) = mpsc::sync_channel(1);
        let first = pool.acquire().unwrap();
        Arc::get_mut(first).unwrap().fill(17);
        let first_pointer = first.as_ptr();
        tx.try_send(Arc::clone(first)).unwrap();
        let second = pool.acquire().unwrap();
        Arc::get_mut(second).unwrap().fill(23);
        let in_use = Arc::clone(second);
        assert!(pool.acquire().is_none());
        let queued = rx.recv().unwrap();
        assert!(queued.iter().all(|byte| *byte == 17));
        assert!(in_use.iter().all(|byte| *byte == 23));
        assert!(pool.acquire().is_none());
        drop(queued);
        let recycled = pool.acquire().unwrap();
        assert_eq!(recycled.as_ptr(), first_pointer);
        Arc::get_mut(recycled).unwrap().fill(42);
        assert!(in_use.iter().all(|byte| *byte == 23));
        drop(pool);
        assert!(in_use.iter().all(|byte| *byte == 23));
    }
}
