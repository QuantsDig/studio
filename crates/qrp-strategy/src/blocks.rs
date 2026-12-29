//! What the blocks of a Preview share: the facts that do not depend on a set (`SharedFacts`),
//! the mapped data of a block (`BlockData`, `BlockFiles`) and the windows' hold on them
//! (`WindowBlocks`, `PassBlocks`).

use std::fs::File;
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

use qrp_data::Window;
use qrp_data::fsys::FileExt;

use crate::area::{QUALIFICATION, RoleBlock, RoleReader};
use crate::definition::{Role, Strategy};
use crate::facts::{Common, Group};
use crate::preview::{PreviewError, io_error};

/// The facts of every block that do not depend on a set's Filter, Entry or threshold
/// ([`Common`]), built once for the sets of a sweep that share their Exit (and so their
/// qualification and prices). A block's facts are built by the first set that reaches it
/// and kept until every set of the group has passed it.
pub(crate) struct SharedFacts {
    pub(crate) blocks: Vec<Mutex<SharedBlock>>,
}

pub(crate) struct SharedBlock {
    pub(crate) facts: Option<Arc<Common>>,
    /// The sets that have not passed the block yet.
    pub(crate) waiting: usize,
}

impl SharedFacts {
    pub(crate) fn new(blocks: usize, sets: usize) -> SharedFacts {
        SharedFacts::waiting(vec![sets; blocks])
    }

    /// Per block, the number of sets whose days are in it.
    pub(crate) fn waiting(sets: Vec<usize>) -> SharedFacts {
        SharedFacts {
            blocks: sets
                .into_iter()
                .map(|waiting| {
                    Mutex::new(SharedBlock {
                        facts: None,
                        waiting,
                    })
                })
                .collect(),
        }
    }

    pub(crate) fn lock(&self, b: usize) -> std::sync::MutexGuard<'_, SharedBlock> {
        self.blocks[b].lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Block `b`'s facts; the first set to ask builds them with `build` (the others wait).
    pub(crate) fn block(&self, b: usize, build: impl FnOnce() -> Common) -> Arc<Common> {
        let mut slot = self.lock(b);
        let facts = slot.facts.get_or_insert_with(|| Arc::new(build()));
        Arc::clone(facts)
    }

    /// One set of the group is done with block `b` (passed it, or stopped before it).
    pub(crate) fn passed(&self, b: usize) {
        let mut slot = self.lock(b);
        slot.waiting = slot.waiting.saturating_sub(1);
        if slot.waiting == 0 {
            slot.facts = None;
        }
    }
}

/// What the day loop reads of a block: its mapped files, role cells and qualification bytes.
pub(crate) struct BlockData<'v> {
    /// The block's mapped files: its own, or the one the sets of a grid share
    /// ([`SharedWindows`]).
    pub(crate) window: Arc<Window<'v>>,
    pub(crate) filter: Option<RoleBlock>,
    pub(crate) entry: RoleBlock,
    pub(crate) selection: Option<RoleBlock>,
    pub(crate) exit: RoleBlock,
    /// The columns of the decisions that read the held position, by group.
    pub(crate) positions: [Vec<RoleBlock>; 4],
    pub(crate) qualified: Vec<u8>,
}

impl BlockData<'_> {
    /// About what the block takes once read: its role cells (8 bytes and a reason), its
    /// qualification bytes and its bars.
    pub(crate) fn bytes(&self) -> usize {
        /// About the bytes of the daily bars and adjustments of an instrument's day.
        const BAR_BYTES: usize = 64;
        let cells = self.qualified.len();
        let roles = 2
            + usize::from(self.filter.is_some())
            + usize::from(self.selection.is_some())
            + self.positions.iter().map(Vec::len).sum::<usize>();
        cells * (roles * 9 + 1 + BAR_BYTES)
    }
}

/// The files of a Strategy's roles and qualification in its area.
pub(crate) struct BlockFiles {
    pub(crate) filter: Option<RoleReader>,
    pub(crate) entry: RoleReader,
    pub(crate) selection: Option<RoleReader>,
    pub(crate) exit: RoleReader,
    pub(crate) qualification: File,
    pub(crate) positions: [Vec<RoleReader>; 4],
}

impl BlockFiles {
    pub(crate) fn open(roles: &Path, strategy: &Strategy) -> Result<BlockFiles, PreviewError> {
        let open = |role: Role| RoleReader::open(roles, role.code()).map_err(io_error);
        let mut positions: [Vec<RoleReader>; 4] = Default::default();
        for column in strategy.columns() {
            let group = if column.stem.starts_with("exit.m") {
                0
            } else if column.stem.starts_with("exit1.m") {
                1
            } else if column.stem.starts_with("snap.") {
                2
            } else if column.stem.starts_with("track") {
                3
            } else {
                continue;
            };
            positions[group].push(RoleReader::open(roles, column.stem).map_err(io_error)?);
        }
        Ok(BlockFiles {
            filter: strategy
                .filter
                .is_some()
                .then(|| open(Role::Filter))
                .transpose()?,
            entry: open(Role::Entry)?,
            selection: strategy
                .selection
                .is_some()
                .then(|| open(Role::Selection))
                .transpose()?,
            exit: open(Role::Exit)?,
            qualification: File::open(roles.join(QUALIFICATION)).map_err(io_error)?,
            positions,
        })
    }

    pub(crate) fn load<'v>(
        &self,
        window: Arc<Window<'v>>,
        n: usize,
        block: Range<usize>,
    ) -> Result<BlockData<'v>, PreviewError> {
        let read = |file: &RoleReader| {
            let mut cells = RoleBlock::default();
            file.read(n, block.clone(), &mut cells).map_err(io_error)?;
            Ok::<_, PreviewError>(cells)
        };
        let mut positions: [Vec<RoleBlock>; 4] = Default::default();
        for (files, cells) in self.positions.iter().zip(positions.iter_mut()) {
            for file in files {
                cells.push(read(file)?);
            }
        }
        let mut qualified = vec![0; n * block.len()];
        self.qualification
            .read_exact_at(&mut qualified, (n * block.start) as u64)
            .map_err(io_error)?;
        Ok(BlockData {
            window,
            filter: self.filter.as_ref().map(read).transpose()?,
            entry: read(&self.entry)?,
            selection: self.selection.as_ref().map(read).transpose()?,
            exit: read(&self.exit)?,
            positions,
            qualified,
        })
    }
}

/// The mapped Data Plane files of each block, shared by the sets of a grid whose day loops
/// run at once ([`crate::preview_window_sets`]): the bars and adjustments are the same for
/// every set (read only), so the sets reading a block map it once between them, and it is
/// unmapped when the last of them drops it. What differs by set (its role cells, its
/// holdings and fills) stays the set's own.
pub(crate) struct SharedWindows<'v> {
    blocks: Vec<Mutex<Weak<Window<'v>>>>,
}

impl<'v> SharedWindows<'v> {
    pub(crate) fn new(blocks: usize) -> SharedWindows<'v> {
        SharedWindows {
            blocks: (0..blocks).map(|_| Mutex::new(Weak::new())).collect(),
        }
    }

    /// Block `b`'s mapped files: the ones a set holds now, else mapped with `map`.
    pub(crate) fn window(
        &self,
        b: usize,
        map: impl FnOnce() -> Result<Window<'v>, PreviewError>,
    ) -> Result<Arc<Window<'v>>, PreviewError> {
        let mut slot = self.blocks[b].lock().unwrap_or_else(|e| e.into_inner());
        if let Some(window) = slot.upgrade() {
            return Ok(window);
        }
        let window = Arc::new(map()?);
        *slot = Arc::downgrade(&window);
        Ok(window)
    }
}

/// The bytes of mapped blocks the windows of one set keep for each other: a block nobody is
/// reading is unmapped beyond them, and mapped again by the next window that has its days.
pub(crate) const WINDOW_BLOCKS_BYTES: usize = 128 << 20;

/// What the windows of one set share of each block, the first to reach it making it, until
/// the last that has days in it passes it. The facts stay until then; the mapped data
/// within [`WINDOW_BLOCKS_BYTES`].
pub(crate) struct WindowBlocks<'v> {
    pub(crate) blocks: Vec<Mutex<WindowBlock<'v>>>,
    /// The mapped files the set shares with the other sets of its grid, when it is in one.
    pub(crate) windows: Option<Arc<SharedWindows<'v>>>,
}

pub(crate) struct WindowBlock<'v> {
    pub(crate) data: Option<Arc<BlockData<'v>>>,
    pub(crate) facts: Option<Arc<Group>>,
    /// The windows that have not passed the block yet.
    pub(crate) waiting: usize,
}

impl<'v> WindowBlocks<'v> {
    /// Per block, the number of windows with days in it.
    pub(crate) fn new(waiting: Vec<usize>) -> WindowBlocks<'v> {
        WindowBlocks {
            blocks: waiting
                .into_iter()
                .map(|waiting| {
                    Mutex::new(WindowBlock {
                        data: None,
                        facts: None,
                        waiting,
                    })
                })
                .collect(),
            windows: None,
        }
    }

    pub(crate) fn lock(&self, b: usize) -> std::sync::MutexGuard<'_, WindowBlock<'v>> {
        self.blocks[b].lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn data(
        &self,
        b: usize,
        load: impl FnOnce() -> Result<BlockData<'v>, PreviewError>,
    ) -> Result<Arc<BlockData<'v>>, PreviewError> {
        let mut slot = self.lock(b);
        if let Some(data) = &slot.data {
            return Ok(Arc::clone(data));
        }
        let data = Arc::new(load()?);
        slot.data = Some(Arc::clone(&data));
        drop(slot);
        self.trim(b);
        Ok(data)
    }

    /// Unmaps the blocks nobody is reading, the earliest first, until the kept ones fit;
    /// block `keep`, just loaded, stays. A block another thread holds locked is left alone.
    pub(crate) fn trim(&self, keep: usize) {
        let held = |slot: &WindowBlock<'v>| slot.data.as_ref().map_or(0, |d| d.bytes());
        let mut total: usize = self
            .blocks
            .iter()
            .filter_map(|block| block.try_lock().ok().map(|slot| held(&slot)))
            .sum();
        for (b, block) in self.blocks.iter().enumerate() {
            if total <= WINDOW_BLOCKS_BYTES {
                return;
            }
            let Ok(mut slot) = block.try_lock() else {
                continue;
            };
            if b != keep
                && slot
                    .data
                    .as_ref()
                    .is_some_and(|d| Arc::strong_count(d) == 1)
            {
                total -= held(&slot);
                slot.data = None;
            }
        }
    }

    pub(crate) fn facts(&self, b: usize, build: impl FnOnce() -> Group) -> Arc<Group> {
        let mut slot = self.lock(b);
        Arc::clone(slot.facts.get_or_insert_with(|| Arc::new(build())))
    }

    pub(crate) fn passed(&self, b: usize) {
        let mut slot = self.lock(b);
        slot.waiting = slot.waiting.saturating_sub(1);
        if slot.waiting == 0 {
            slot.data = None;
            slot.facts = None;
        }
    }
}

/// Gives back a set's blocks of [`SharedFacts`] from `next` on when its day loop ends,
/// however it ends.
pub(crate) struct PassBlocks<'s, 'v> {
    pub(crate) facts: Option<&'s SharedFacts>,
    pub(crate) blocks: Option<&'s WindowBlocks<'v>>,
    pub(crate) next: usize,
    /// The block after the set's last (its days end in the block before).
    pub(crate) end: usize,
}

impl PassBlocks<'_, '_> {
    pub(crate) fn passed(&mut self, b: usize) {
        if let Some(facts) = self.facts {
            facts.passed(b);
        }
        if let Some(blocks) = self.blocks {
            blocks.passed(b);
        }
        self.next = b + 1;
    }
}

impl Drop for PassBlocks<'_, '_> {
    fn drop(&mut self) {
        if let Some(facts) = self.facts {
            for b in self.next..self.end {
                facts.passed(b);
            }
        }
        if let Some(blocks) = self.blocks {
            for b in self.next..self.end {
                blocks.passed(b);
            }
        }
    }
}
