//! A byte queue of fixed size. Unlike `VecDeque<u8>`, it copies slices whole.

pub struct Ring {
    bytes: Box<[u8]>,
    /// Where the oldest byte is.
    start: usize,
    len: usize,
}

impl Ring {
    pub fn new(size: usize) -> Self {
        Ring {
            bytes: vec![0; size].into_boxed_slice(),
            start: 0,
            len: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn clear(&mut self) {
        self.start = 0;
        self.len = 0;
    }

    /// Adds bytes at the end. The caller has made room for them.
    pub fn push(&mut self, more: &[u8]) {
        let size = self.bytes.len();
        debug_assert!(self.len + more.len() <= size);
        let end = (self.start + self.len) % size;
        let (first, rest) = more.split_at(more.len().min(size - end));
        self.bytes[end..end + first.len()].copy_from_slice(first);
        self.bytes[..rest.len()].copy_from_slice(rest);
        self.len += more.len();
    }

    /// Removes the oldest `count` bytes.
    pub fn drop_front(&mut self, count: usize) {
        debug_assert!(count <= self.len);
        self.start = (self.start + count) % self.bytes.len();
        self.len -= count;
    }

    /// `count` bytes from the `from`th oldest one, in two parts where they wrap.
    pub fn get(&self, from: usize, count: usize) -> (&[u8], &[u8]) {
        debug_assert!(from + count <= self.len);
        let size = self.bytes.len();
        let at = (self.start + from) % size;
        let first = count.min(size - at);
        (&self.bytes[at..at + first], &self.bytes[..count - first])
    }
}
