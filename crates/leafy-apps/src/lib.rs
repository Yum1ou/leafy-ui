//! Built-in LeafyUI apps running inside the shell window model.
//!
//! The directory listing is the only source of truth for Files; nothing is
//! fabricated for the screenshot. Opening a directory or a file is reported
//! back to the shell as an `Open` target so preview and real compositor can
//! share the same navigation logic without spawning from a drawing module.

pub mod calc;
pub mod files;
pub mod gallery;
pub mod notes;
pub mod tasks;
pub mod game;
pub mod icon;
pub mod units;

pub use files::{FileEntry, FilesPanel, FilesHit, layout_for, hit, paint};
pub use gallery::{GalleryPanel, GalleryHit};

pub use notes::{NotesPanel, NotesHit};
pub use tasks::{TasksPanel, TasksHit};
pub use game::{GamePanel, GameHit};
pub use calc::{CalcPanel, CalcHit};
