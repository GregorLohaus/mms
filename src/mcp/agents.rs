//! The coding agents that can be told where mms is, and the command each has for it.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    Agy,
    Codex,
    #[default]
    Claude,
    Pi,
    OpenCode,
}

impl Agent {
    pub const ALL: [Self; 5] = [Self::Agy, Self::Codex, Self::Claude, Self::Pi, Self::OpenCode];

    pub fn label(self) -> &'static str {
        match self {
            Self::Agy => "Agy",
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::Pi => "Pi",
            Self::OpenCode => "OpenCode",
        }
    }

    /// The command that adds mms at `url` to it, for all its user's projects. `again` where it may
    /// have mms at another address already.
    pub fn command(self, url: &str, again: bool) -> String {
        match self {
            Self::Agy => format!("agy mcp add mms {url}"),
            Self::Codex => format!("codex mcp add mms --url {url}"),
            // It adds none that it has.
            Self::Claude if again => format!("claude mcp remove --scope user mms; {}", self.command(url, false)),
            Self::Claude => format!("claude mcp add --transport http --scope user mms {url}"),
            Self::Pi => format!("pi mcp add mms --url {url}"),
            Self::OpenCode => format!("opencode mcp add mms --global --url {url}"),
        }
    }

    /// What there is to know about it besides.
    pub fn note(self) -> &'static str {
        match self {
            Self::Agy => "Agy is Google's Antigravity CLI. A session that is open needs starting again.",
            Self::Codex => "A session of Codex that is open needs starting again.",
            Self::Claude => "Claude Code then has mms in every project. A session that is open needs starting again.",
            Self::Pi => "Needs Pi 0.99 or later, which speaks MCP by itself; an older one has to be updated first. In a session that is open, /reload finds mms.",
            Self::OpenCode => "For OpenCode 2. OpenCode 1 takes the same without --global. A session that is open needs starting again.",
        }
    }
}
