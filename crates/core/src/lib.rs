//! Native filesystem core for Papka. No GUI dependencies.
pub mod directory_watch;
pub mod browser;
pub mod history;
pub mod versions;
pub mod labels;
pub mod kinds;
pub mod jump;
pub mod archive;
pub mod table;
pub mod terminal;
pub mod pdf;
pub mod pdf_text;
pub mod operations;
pub mod bulk_rename;
pub mod search;
pub mod find;
pub mod file_icon;
pub mod shell_verb;
pub mod shell_items;
pub mod shell_new;
pub mod passport;
pub mod project_card;
pub mod inbox;
pub mod update;
pub mod guard;

pub mod workspace;

pub mod folder_copy;
#[cfg(any(windows, test))]
mod reparse;

pub mod persistent_index;
pub mod scan_policy;

pub mod index_watch;

pub mod path_utils;

pub mod folder_size;

pub mod folder_compare;

pub mod dwg;

pub mod operation_journal;

pub mod sort;
pub mod manual_order;
pub mod marked;

pub mod format;

pub mod places;
pub mod network;

pub mod selection;

pub mod clipboard;

pub mod recycle_bin;

pub mod thumbnail;
pub mod preview_host;
#[cfg(windows)]
mod document_preview;

mod undo_snapshot;
mod native_copy;
mod copy_verification;
mod cross_volume_move;
mod replacement;

pub mod interface;

pub mod panes;

pub mod projects;

#[cfg(windows)]
pub mod shell_drag;
#[cfg(windows)]
pub mod shell_menu;

pub mod inbox_preview;
pub mod word_text;

pub mod transfer_access;

pub mod virtual_clipboard;
pub mod wallpaper;
mod sqlite_util;
