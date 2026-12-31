//! ruqam-eye-map: the project eye for AI coding agents.
//!
//! One binary carries the whole tool: the background watcher daemon, the query
//! engine, the MCP stdio server and the installer for agent harnesses.

pub mod commands;
pub mod daemon;
pub mod hook;
pub mod index;
pub mod lang;
pub mod lsp;
pub mod mcp;
pub mod model;
pub mod proto;
pub mod query;
pub mod resolve;
pub mod setup;
