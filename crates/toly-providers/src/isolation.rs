//! Linux profile isolation.

mod environment;
mod files;
mod links;
mod seed;
mod strategy;

pub use environment::{
    ENV_HOME, ENV_XDG_CACHE_HOME, ENV_XDG_CONFIG_HOME, ENV_XDG_DATA_HOME, ENV_XDG_STATE_HOME,
    ProfileEnvironment,
};
pub(crate) use files::create_private_dir_all;
pub use files::write_bytes_atomic;
pub use seed::OPENCODE_SERVICE_CONFIG;
pub use strategy::{
    DEFAULT_SHARED_HOME_LINKS, FAKE_HOME_SUBDIR, IsolationStrategy, JsonKeyMerge, SharedLink,
    TomlKeyMerge,
};

#[cfg(test)]
mod tests;
