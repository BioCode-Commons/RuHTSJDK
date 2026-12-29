// Clean-room unit 08: java.util.PriorityQueue and PriorityBlockingQueue.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/priority_queue.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 08.

//! Single-threaded priority queues. See MODEL.md Q1–Q6.
//! If comparisons can fail, read the exception-state contract on [Heap].
#![forbid(unsafe_code)]

pub trait JavaComparator<T> {
    type Error;
    fn compare(&mut self, a: &T, b: &T) -> Result<i32, Self::Error>;
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IllegalArgument;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceKind {
    PriorityQueue,
    PriorityBlockingQueue,
    SortedSet,
    Other,
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct ExceptionState {
    /// (destination, source) for an unresolved duplicate reference.
    pub duplicate: Option<(usize, usize)>,
    /// A Java null past the last non-null slot.
    pub trailing_null: bool,
}
pub type JavaPriorityQueue<T, C> = Heap<T, C, false>;
pub type JavaPriorityBlockingQueue<T, C> = Heap<T, C, true>;

/// Rules 7–8. If the comparator can throw, install a copier for reference
/// handles and (for blocking positional removals) a null representation.
/// Otherwise check exception_state after Err. While unresolved, use slots,
/// len, peek, resolve or clear only. Owned results cannot encode an alias
/// of arbitrary T or a Java null. Successful normal paths need neither hook.
pub struct Heap<T, C: JavaComparator<T>, const BLOCK: bool> {
    items: Vec<T>,
    order: C,
    copy: Option<fn(&T) -> T>,
    null: Option<fn() -> T>,
    same: Option<fn(&T, &T) -> bool>,
    pending: ExceptionState,
}
struct Interrupted<E> {
    error: E,
    here: usize,
    from: usize,
}

impl<T, C: JavaComparator<T>, const B: bool> Heap<T, C, B> {
    pub fn new(comparator: C) -> Self {
        Self {
            items: Vec::new(),
            order: comparator,
            copy: None,
            null: None,
            same: None,
            pending: ExceptionState::default(),
        }
    }
    // Rule 1, Q1. Allocation can be deferred independently of the order.
    pub fn with_initial_capacity(n: i32, comparator: C) -> Result<Self, IllegalArgument> {
        if n <= 0 {
            return Err(IllegalArgument);
        }
        let mut q = Self::new(comparator);
        q.items.reserve_exact((n as usize).min(1 << 20));
        Ok(q)
    }
    // Rule 4, Q2.
    pub fn from_collection(
        items: Vec<T>,
        source: SourceKind,
        comparator: C,
    ) -> Result<Self, C::Error> {
        let mut q = Self::new(comparator);
        q.items = items;
        let own = if B {
            SourceKind::PriorityBlockingQueue
        } else {
            SourceKind::PriorityQueue
        };
        if source != SourceKind::SortedSet && source != own {
            for x in (0..q.items.len() / 2).rev() {
                q.travel::<false, false>(x, &mut [])
                    .map_err(|stop| stop.error)?;
            }
        }
        Ok(q)
    }
    pub fn comparator(&self) -> &C {
        &self.order
    }
    pub fn comparator_mut(&mut self) -> &mut C {
        &mut self.order
    }
    /// Rules 5, 6. Only necessary when several slots refer to the same object.
    pub fn set_identity(&mut self, same: fn(&T, &T) -> bool) {
        self.same = Some(same);
    }
    pub fn exception_state(&self) -> Option<ExceptionState> {
        (self.pending.duplicate.is_some() || self.pending.trailing_null).then_some(self.pending)
    }
    /// Rule 8. Install hooks for subsequent failures and resolve any pending one.
    pub fn resolve(&mut self, copy: fn(&T) -> T, null: Option<fn() -> T>) {
        self.copy = Some(copy);
        self.null = null;
        if let Some((i, j)) = self.pending.duplicate.take() {
            if let Some(v) = self.items.get(j).map(copy) {
                if let Some(dst) = self.items.get_mut(i) {
                    *dst = v;
                }
            }
        }
        if let Some(make) = null {
            if self.pending.trailing_null {
                self.items.push(make());
                self.pending.trailing_null = false;
            }
        }
    }
    pub fn len(&self) -> usize {
        self.items.len() + usize::from(self.pending.trailing_null)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn clear(&mut self) {
        self.items.clear();
        self.pending = ExceptionState::default();
    }
    fn read(&self, i: usize) -> Option<&T> {
        match self.pending.duplicate {
            Some((dst, src)) if dst == i => self.items.get(src),
            _ => self.items.get(i),
        }
    }
    pub fn peek(&self) -> Option<&T> {
        self.read(0)
    }
    /// All public positions. A missing null hook results in a final None.
    pub fn slots(&self) -> impl ExactSizeIterator<Item = Option<&T>> {
        (0..self.len()).map(|i| self.read(i))
    }
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.slots().flatten()
    }
    pub fn into_vec(self) -> Vec<T> {
        self.items
    }
    pub fn try_into_vec(self) -> Result<Vec<T>, ExceptionState> {
        if let Some(e) = self.exception_state() {
            return Err(e);
        }
        Ok(self.items)
    }
    pub fn contains_where(&self, pred: impl FnMut(&T) -> bool) -> bool {
        self.iter().any(pred)
    }

    // Rules 2–3 (Q1–Q3). Leave enough information to realize the partial
    // copy semantics of rule 7 if a comparison interrupts the walk.
    #[inline]
    fn travel<const UP: bool, const TRACK: bool>(
        &mut self,
        mut here: usize,
        labels: &mut [usize],
    ) -> Result<usize, Interrupted<C::Error>> {
        let a = &mut self.items;
        let mut from = here;
        loop {
            let interrupted = |error| Interrupted { error, here, from };
            let target = if UP {
                if here == 0 {
                    break;
                }
                (here - 1) / 2
            } else {
                if here >= a.len() / 2 {
                    break;
                }
                let left = 2 * here + 1;
                let right = left + 1;
                let choose_right = right < a.len()
                    && self
                        .order
                        .compare(&a[left], &a[right])
                        .map_err(interrupted)?
                        > 0;
                left + usize::from(choose_right)
            };
            let sign = self
                .order
                .compare(&a[here], &a[target])
                .map_err(interrupted)?;
            if if UP { sign >= 0 } else { sign <= 0 } {
                break;
            }
            a.swap(here, target);
            if TRACK {
                labels.swap(here, target);
            }
            from = here;
            here = target;
        }
        Ok(here)
    }
    // 7, 8 (Q3). The last completed copy leaves its source visible too.
    #[cold]
    fn duplicate(&mut self, here: usize, from: usize) {
        if let Some(copy) = self.copy {
            self.items[here] = copy(&self.items[from]);
        } else {
            self.pending.duplicate = Some((here, from));
        }
    }
    pub fn offer(&mut self, item: T) -> Result<(), C::Error> {
        let end = self.items.len();
        self.items.push(item);
        if let Err(Interrupted { error, here, from }) = self.travel::<true, false>(end, &mut []) {
            if here == end || from == end {
                self.items.swap_remove(here);
            } else {
                self.items.pop();
                self.duplicate(here, from);
            }
            return Err(error);
        }
        Ok(())
    }
    pub fn add(&mut self, item: T) -> Result<bool, C::Error> {
        self.offer(item)?;
        Ok(true)
    }
    pub fn add_all(&mut self, items: impl IntoIterator<Item = T>) -> Result<bool, C::Error> {
        let mut changed = false;
        for t in items {
            self.offer(t)?;
            changed = true;
        }
        Ok(changed)
    }
    // Rules 3, 5, 7. DOWN failure before any move leaves the victim at
    // its old position. On the upward leg that position is already filled.
    #[inline]
    fn extract<const POSITIONAL: bool, const TRACK: bool>(
        &mut self,
        i: usize,
        labels: &mut Vec<usize>,
    ) -> Result<(T, usize), C::Error> {
        let old = self.items.swap_remove(i);
        if TRACK {
            labels.swap_remove(i);
        }
        if i == self.items.len() {
            return Ok((old, i));
        }
        let mut rising = false;
        let mut walk = self.travel::<false, TRACK>(i, labels);
        if POSITIONAL {
            if let Ok(j) = walk {
                if j == i
                    || self
                        .same
                        .is_some_and(|eq| eq(&self.items[i], &self.items[j]))
                {
                    rising = true;
                    walk = self.travel::<true, TRACK>(i, labels);
                }
            }
        }
        match walk {
            Ok(j) => Ok((old, j)),
            Err(Interrupted { error, here, from }) => {
                if here != from {
                    self.duplicate(here, from);
                } else if !rising {
                    self.items[here] = old;
                }
                if B && POSITIONAL {
                    if let Some(make) = self.null {
                        self.items.push(make());
                    } else {
                        self.pending.trailing_null = true;
                    }
                }
                Err(error)
            }
        }
    }
    pub fn poll(&mut self) -> Result<Option<T>, C::Error> {
        if self.items.is_empty() {
            return Ok(None);
        }
        self.extract::<false, false>(0, &mut Vec::new())
            .map(|x| Some(x.0))
    }
    pub fn remove_where(&mut self, is_it: impl FnMut(&T) -> bool) -> Result<Option<T>, C::Error> {
        let Some(i) = self.items.iter().position(is_it) else {
            return Ok(None);
        };
        self.extract::<true, false>(i, &mut Vec::new())
            .map(|x| Some(x.0))
    }
    // 6 (Q4). Live cursor with deferred labels, or a blocking snapshot.
    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) -> Result<(), C::Error> {
        let mut labels: Vec<_> = (0..self.items.len()).collect();
        let mut deferred = Vec::new();
        if B {
            deferred.extend(0..labels.len());
        } else {
            let mut cursor = 0;
            while cursor < labels.len() {
                if keep(&self.items[cursor]) {
                    cursor += 1;
                    continue;
                }
                let (_, j) = self.extract::<true, true>(cursor, &mut labels)?;
                if j < cursor {
                    deferred.push(labels[j]);
                    cursor += 1;
                }
            }
        }
        for id in deferred {
            if let Some(i) = labels.iter().position(|&x| x == id) {
                if !keep(&self.items[i]) {
                    let target = self
                        .same
                        .and_then(|eq| self.items.iter().position(|x| eq(x, &self.items[i])))
                        .unwrap_or(i);
                    if target != i {
                        labels.swap(i, target);
                    }
                    self.extract::<true, true>(target, &mut labels)?;
                }
            }
        }
        Ok(())
    }
}
impl<T, C: JavaComparator<T>> Heap<T, C, true> {
    pub fn put(&mut self, item: T) -> Result<(), C::Error> {
        self.offer(item)
    }
    /// None means take would wait on this thread.
    pub fn take(&mut self) -> Result<Option<T>, C::Error> {
        self.poll()
    }
    // 7 (Q3). A reference copy is necessary if poll throws after delivery.
    pub fn drain_to(&mut self, out: &mut Vec<T>, limit: usize) -> Result<usize, C::Error>
    where
        T: Clone,
    {
        let count = self.items.len().min(limit);
        for _ in 0..count {
            out.push(self.items[0].clone());
            self.poll()?;
        }
        Ok(count)
    }
}
