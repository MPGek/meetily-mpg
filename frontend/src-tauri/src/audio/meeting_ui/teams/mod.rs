//! Naming system-channel speakers from the Microsoft Teams desktop call
//! window (change teams-ui-speaker-names). The pure parts (tile names,
//! activity timeline, attribution rules) build on every platform; the
//! observer that reads the window's UI Automation tree is Windows-only.

pub mod activity;
pub mod activity_file;
pub mod attribution;
pub mod names;
pub mod observer;
