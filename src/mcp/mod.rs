//! How coding agents (Claude Code, Codex and others) reach mms: a server of the Model Context Protocol
//! in the app, at an address on this computer. What a tool is, is in `tool`; mms's own are in
//! `app::tools`, `server` speaks the protocol over HTTP, and `agents` knows how each agent is told
//! where that is.

pub mod agents;
pub mod server;
pub mod tool;
#[cfg(test)]
pub mod tests;
