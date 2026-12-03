//! Strongly typed participant roles shared by messaging handlers and responses.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// A participant's permission level within a conversation.
///
/// The lowercase Serde names match the PostgreSQL `member_role` labels and
/// the values exposed by the HTTP API.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum MemberRole {
    /// A regular conversation participant.
    Member,
    /// A group administrator.
    Admin,
}

impl MemberRole {
    /// Return the PostgreSQL enum label used when writing this role.
    pub(super) fn as_db_value(self) -> &'static str {
        match self {
            Self::Member => "member",
            Self::Admin => "admin",
        }
    }

    /// Convert a PostgreSQL enum label to its strongly typed Rust value.
    pub(super) fn from_db_label(value: &str) -> Option<Self> {
        match value {
            "member" => Some(Self::Member),
            "admin" => Some(Self::Admin),
            _ => None,
        }
    }
}
