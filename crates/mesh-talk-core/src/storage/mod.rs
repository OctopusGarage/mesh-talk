pub(crate) mod database;
pub mod encryption;
pub mod errors;
pub mod file_manager;
pub mod record_log;
pub mod serialization;
pub mod work_summary;

#[cfg(test)]
mod tests;

pub mod profile;
pub(crate) mod space;

/// Static source sites and numeric write counts for opt-in host diagnostics.
pub const SQL_WORK_TARGET: &str = "mesh_talk::sql_write_work";
