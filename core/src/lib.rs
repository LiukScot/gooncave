/// Prints to stderr and adds the line to the app log, unless logs are off. Being declared first,
/// it replaces the standard `eprintln!` in every module of this crate; the desktop and iPhone
/// shells import it.
#[macro_export]
macro_rules! eprintln {
    ($($argument:tt)*) => {
        $crate::app_log::print(&format!($($argument)*))
    };
}

pub mod app_log;
pub mod app_update;
mod auto_favorite;
pub mod background;
mod backup;
mod best_quality;
mod booru_engines;
mod booru_favorites;
mod booru_http;
mod booru_votes;
mod boorus;
pub mod browser;
mod cache;
pub mod db;
pub mod decoder;
mod drive;
mod duplicate_policy;
mod duplicates;
mod explore;
mod explore_copies;
mod favorite_library;
mod favorite_links;
mod favorites;
pub mod files;
mod gallery_matches;
pub mod google;
pub mod http;
pub mod library;
mod library_move;
pub mod media;
pub mod native_share;
mod originals;
pub mod photos;
mod post_comments;
mod post_text;
mod read_history;
mod remote_folder;
mod search;
mod settings;
mod site_removal;
mod site_tags;
mod source_jobs;
mod source_matches;
mod source_remote;
mod source_routes;
mod source_store;
mod subscription_feed;
mod subscription_remote;
mod subscription_store;
mod subscriptions;
mod sync;
pub use sync::limit_memory_arenas;
mod tags;
pub mod transfers;
mod wd14;
pub mod wd14_inference;
mod wd14_model;
mod wd14_store;
mod webdav;

use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
    Storage(String),
    Invalid(String),
    Unavailable(&'static str),
    Remote(String),
    /// The post no longer exists on its site, so nothing can be done to it there.
    Gone(String),
    /// A booru asking for a pause (a CAPTCHA or a rate limit) that lifts by
    /// itself; `code` tells the client it may send the request again later.
    Refused {
        code: &'static str,
        message: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Sqlite(error) => error.fmt(formatter),
            Self::Storage(message)
            | Self::Invalid(message)
            | Self::Remote(message)
            | Self::Gone(message) => formatter.write_str(message),
            Self::Unavailable(message) => formatter.write_str(message),
            Self::Refused { message, .. } => formatter.write_str(message),
        }
    }
}

impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

mod tag_import;
