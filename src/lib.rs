//! League Login core: credential storage, Riot Client automation and the
//! encrypted backup format. The GUI/CLI front-ends sit on top of this.

pub mod backup;
pub mod creds;
pub mod ipc;
pub mod log;
pub mod login;
pub mod meta;
pub mod paths;
pub mod process;
pub mod riot_api;
pub mod settings;
pub mod uia;
pub mod install;
pub mod update;
pub mod win;
