//! The home page's model: what a signed-in person sees first on a server
//! (`GET /api/v1/home`, and the `/home` page drawn from it). Shared so the
//! desktop's start screen can show the same sections for a connected
//! server.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::analysis::JobStatus;
use crate::work::MyWork;

/// Everything on the home page, already filtered by what the caller may
/// see, in one reply.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HomeSummary {
    /// The server's name.
    pub server: String,
    pub user: HomeUser,
    /// The slide opened last, to carry on with.
    #[serde(rename = "continue", default, skip_serializing_if = "Option::is_none")]
    pub continue_with: Option<RecentSlide>,
    /// Cases assigned to the caller in review workflows.
    pub work: MyWork,
    /// Reader studies the caller reads or coordinates.
    #[serde(default)]
    pub studies: Vec<Value>,
    /// The caller's analysis jobs that are running, or finished in the
    /// last day.
    #[serde(default)]
    pub jobs: Vec<JobStatus>,
    /// Projects the caller may see, most recently opened first.
    #[serde(default)]
    pub projects: Vec<HomeProject>,
    /// Slides the caller opened lately, newest first (not counting
    /// `continue`).
    #[serde(default)]
    pub recent: Vec<RecentSlide>,
    pub help: HomeHelp,
    /// Counts for administrators; absent for everyone else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin: Option<HomeAdmin>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HomeUser {
    pub login: String,
    pub name: String,
    pub admin: bool,
}

/// A slide someone opened, with where to open it again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecentSlide {
    pub project: String,
    pub project_name: String,
    pub slide: String,
    pub slide_name: String,
    /// When, as `YYYY-MM-DDTHH:MM:SSZ`.
    pub at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HomeProject {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub group: String,
    /// The permission level that holds for the caller, such as
    /// `read-annotate`: the group's, or the one the project is shared at
    /// with them.
    pub level: String,
    pub owner: String,
    /// The caller is not in the group: the project is shared with them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    /// How many people wait for access, for those who may give it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<usize>,
    pub slides: usize,
    /// When the caller last opened a slide in it, if ever.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_opened: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HomeHelp {
    /// The documentation, when the server has some or links to some.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
    /// The remote MCP address, for Claude or another agent.
    pub mcp: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HomeAdmin {
    pub users: usize,
    pub groups: usize,
    /// Single sign-on providers by id.
    #[serde(default)]
    pub providers: Vec<String>,
}
