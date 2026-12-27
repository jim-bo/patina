//! Who may do what in a project: OMERO-style group permission levels.
//!
//! A local project has no permissions: you own everything, so
//! [`Access::local`] allows every action. On a Patina server each project
//! belongs to a group and an owner, and the group's [`PermissionLevel`]
//! decides what the other members may do. The server checks every request
//! with [`Access::check`]; the desktop app calls the same function to grey
//! out forbidden actions and show the reason, so the two never disagree.
//!
//! The levels follow OMERO's group permissions:
//!
//! | Level | Other members' projects |
//! | --- | --- |
//! | Private | not visible |
//! | Read-only | visible; cannot annotate |
//! | Read-annotate | visible; may add annotations, tags and key-values, but edit only their own annotations |
//! | Read-write | visible; may edit everything, as if they owned it |
//!
//! A project's owner may do everything in it except edit other people's
//! annotations, which follows the level. Group owners and server admins may
//! do everything on every project in the group, at any level.
//!
//! A project can also be shared, with one person or with another group, to
//! view, to annotate or to edit. What someone may do is then the higher of
//! the group's level (for its members) and the level it is shared at, read
//! by the same table.

use serde::{Deserialize, Serialize};

/// A group's permission level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum PermissionLevel {
    Private,
    ReadOnly,
    ReadAnnotate,
    ReadWrite,
}

impl PermissionLevel {
    pub const ALL: [PermissionLevel; 4] = [
        PermissionLevel::Private,
        PermissionLevel::ReadOnly,
        PermissionLevel::ReadAnnotate,
        PermissionLevel::ReadWrite,
    ];

    /// `private`, `read-only`, `read-annotate` or `read-write`.
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionLevel::Private => "private",
            PermissionLevel::ReadOnly => "read-only",
            PermissionLevel::ReadAnnotate => "read-annotate",
            PermissionLevel::ReadWrite => "read-write",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.as_str() == s)
    }

    /// What a project shared at this level is shared for.
    pub fn purpose(self) -> &'static str {
        match self {
            PermissionLevel::Private => "nothing",
            PermissionLevel::ReadOnly => "viewing",
            PermissionLevel::ReadAnnotate => "viewing and annotating",
            PermissionLevel::ReadWrite => "editing",
        }
    }
}

/// A member's role in a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum GroupRole {
    Member,
    /// Manages the group's members and may change every project in it.
    Owner,
}

/// Kinds of action, from least to most privileged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// See the project, its slides, pixels and annotations.
    View,
    /// Add annotations, tags and key-value pairs (OMERO counts tags and
    /// key-values as annotations), and edit one's own annotations.
    Annotate,
    /// Change or delete annotations someone else owns.
    EditOthersAnnotations,
    /// Change the project itself: names, datasets, slide fields, display
    /// settings, thumbnails; add and remove slides.
    Organise,
    /// Delete the project, move it to another group, relink its files.
    Manage,
}

impl Action {
    fn verb(self) -> &'static str {
        match self {
            Action::View => "see",
            Action::Annotate => "annotate",
            Action::EditOthersAnnotations => "edit other people's annotations in",
            Action::Organise => "change",
            Action::Manage => "manage",
        }
    }
}

/// What the signed-in user may do in one project, and why not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Access {
    /// The signed-in user's login.
    pub user: String,
    /// The project owner's login.
    pub owner: String,
    /// The group the project belongs to; `None` for local projects.
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub level: Option<PermissionLevel>,
    /// The user's role in that group, if a member.
    #[serde(default)]
    pub role: Option<GroupRole>,
    /// Server administrators may do everything.
    #[serde(default)]
    pub admin: bool,
    /// The highest level the project is shared at with the user, by name or
    /// through a group of theirs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<PermissionLevel>,
}

impl Access {
    /// A local project: the user owns it and may do everything.
    pub fn local(user: &str) -> Self {
        Self {
            user: user.to_owned(),
            owner: user.to_owned(),
            group: None,
            level: None,
            role: None,
            admin: false,
            shared: None,
        }
    }

    /// The level that holds for the user: the group's, for a member, or the
    /// one the project is shared at, whichever allows more.
    pub fn level_here(&self) -> Option<PermissionLevel> {
        self.group_level().max(self.shared)
    }

    /// The group's level, for a member of it.
    fn group_level(&self) -> Option<PermissionLevel> {
        self.role.and(self.level)
    }

    /// True for a project with no group (local): every action is allowed.
    pub fn is_local(&self) -> bool {
        self.group.is_none()
    }

    pub fn is_owner(&self) -> bool {
        self.user == self.owner
    }

    /// Group owner, admin, or a local project.
    fn has_full_rights(&self) -> bool {
        self.is_local() || self.admin || self.role == Some(GroupRole::Owner)
    }

    /// `Ok` if the action is allowed, otherwise the reason, ready to show
    /// next to a greyed-out control.
    pub fn check(&self, action: Action) -> Result<(), String> {
        if self.has_full_rights() {
            return Ok(());
        }
        // A project's owner may do everything in it except change other
        // people's annotations, which follows the group level as for
        // everyone else (in a read-annotate group, nobody edits anyone
        // else's annotations).
        if self.is_owner() && action != Action::EditOthersAnnotations {
            return Ok(());
        }
        let Some(level) = self.level_here() else {
            return Err(match self.level {
                Some(_) => format!(
                    "You are not a member of the group {}.",
                    self.group.as_deref().unwrap_or("")
                ),
                None => self.deny(action, None),
            });
        };
        let ok = match action {
            Action::View => level != PermissionLevel::Private,
            Action::Annotate => level >= PermissionLevel::ReadAnnotate,
            Action::EditOthersAnnotations | Action::Organise => level == PermissionLevel::ReadWrite,
            Action::Manage => false,
        };
        if ok {
            Ok(())
        } else {
            Err(self.deny(action, Some(level)))
        }
    }

    pub fn allows(&self, action: Action) -> bool {
        self.check(action).is_ok()
    }

    /// May the user change or delete an annotation owned by `owner`?
    /// Annotations with no owner belong to the project owner.
    pub fn check_annotation(&self, owner: Option<&str>) -> Result<(), String> {
        let owner = owner.filter(|o| !o.is_empty()).unwrap_or(&self.owner);
        if owner == self.user {
            self.check(Action::Annotate)
        } else {
            self.check(Action::EditOthersAnnotations).map_err(|_| {
                let why = match self.group_level() {
                    Some(l) if self.shared <= Some(l) => format!(" in a {} group", l.as_str()),
                    _ => String::new(),
                };
                format!("This annotation belongs to {owner}; you can edit only your own{why}.")
            })
        }
    }

    fn deny(&self, action: Action, level: Option<PermissionLevel>) -> String {
        let whose = format!("{}'s project", self.owner);
        match (action, level) {
            (Action::Manage, _) => format!(
                "Only {} or a group owner can {} {whose}.",
                self.owner,
                action.verb()
            ),
            (_, Some(l)) if self.shared > self.group_level() => format!(
                "You cannot {} {whose}: it is shared with you for {}.",
                action.verb(),
                l.purpose()
            ),
            (_, Some(l)) => format!(
                "You cannot {} {whose}: the group {} is {}.",
                action.verb(),
                self.group.as_deref().unwrap_or(""),
                l.as_str()
            ),
            (_, None) => format!("You cannot {} {whose}.", action.verb()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(level: PermissionLevel) -> Access {
        Access {
            user: "bob".into(),
            owner: "alice".into(),
            group: Some("lab".into()),
            level: Some(level),
            role: Some(GroupRole::Member),
            admin: false,
            shared: None,
        }
    }

    #[test]
    fn levels_follow_omero() {
        use Action::*;
        use PermissionLevel::*;
        let table = [
            (Private, [false, false, false, false, false]),
            (ReadOnly, [true, false, false, false, false]),
            (ReadAnnotate, [true, true, false, false, false]),
            (ReadWrite, [true, true, true, true, false]),
        ];
        for (level, expected) in table {
            let a = member(level);
            let got =
                [View, Annotate, EditOthersAnnotations, Organise, Manage].map(|x| a.allows(x));
            assert_eq!(got, expected, "{level:?}");
        }
    }

    #[test]
    fn owners_and_admins_may_do_everything() {
        for level in PermissionLevel::ALL {
            let mut a = member(level);
            a.role = Some(GroupRole::Owner);
            assert!(a.allows(Action::Manage));
            let mut a = member(level);
            a.admin = true;
            assert!(a.allows(Action::Manage));
            let mut a = member(level);
            a.user = "alice".into();
            assert!(a.allows(Action::Manage));
        }
        assert!(Access::local("me").allows(Action::Manage));
    }

    #[test]
    fn project_owners_do_not_edit_others_annotations_below_read_write() {
        let mut a = member(PermissionLevel::ReadAnnotate);
        a.user = "alice".into();
        assert!(a.allows(Action::Manage));
        assert!(a.check_annotation(Some("alice")).is_ok());
        assert!(a.check_annotation(None).is_ok());
        assert!(a.check_annotation(Some("bob")).is_err());
        a.level = Some(PermissionLevel::ReadWrite);
        assert!(a.check_annotation(Some("bob")).is_ok());
    }

    #[test]
    fn read_annotate_edits_only_own_annotations() {
        let a = member(PermissionLevel::ReadAnnotate);
        assert!(a.check_annotation(Some("bob")).is_ok());
        let why = a.check_annotation(Some("alice")).unwrap_err();
        assert!(why.contains("belongs to alice"), "{why}");
        // Unowned annotations belong to the project owner.
        assert!(a.check_annotation(None).is_err());
        assert!(
            member(PermissionLevel::ReadWrite)
                .check_annotation(Some("alice"))
                .is_ok()
        );
        // Read-only members cannot even edit their own (they cannot annotate).
        assert!(
            member(PermissionLevel::ReadOnly)
                .check_annotation(Some("bob"))
                .is_err()
        );
    }

    #[test]
    fn reasons_name_the_level() {
        let why = member(PermissionLevel::ReadOnly)
            .check(Action::Annotate)
            .unwrap_err();
        assert_eq!(
            why,
            "You cannot annotate alice's project: the group lab is read-only."
        );
    }

    #[test]
    fn non_members_are_refused() {
        let mut a = member(PermissionLevel::ReadWrite);
        a.role = None;
        assert!(!a.allows(Action::View));
    }

    /// Shared with someone outside the group, a level allows what it allows
    /// a member; for a member the higher of the two holds.
    #[test]
    fn a_shared_project_opens_at_the_level_it_is_shared_at() {
        use Action::*;
        use PermissionLevel::*;
        let outsider = |shared| Access {
            role: None,
            shared,
            ..member(Private)
        };
        let table = [
            (None, [false, false, false, false, false]),
            (Some(ReadOnly), [true, false, false, false, false]),
            (Some(ReadAnnotate), [true, true, false, false, false]),
            (Some(ReadWrite), [true, true, true, true, false]),
        ];
        for (shared, expected) in table {
            let a = outsider(shared);
            let got =
                [View, Annotate, EditOthersAnnotations, Organise, Manage].map(|x| a.allows(x));
            assert_eq!(got, expected, "{shared:?}");
        }
        let mut a = member(ReadAnnotate);
        a.shared = Some(ReadOnly);
        assert_eq!(a.level_here(), Some(ReadAnnotate), "sharing takes nothing");
        a.shared = Some(ReadWrite);
        assert!(a.allows(Organise));
        assert_eq!(
            outsider(Some(ReadOnly)).check(Annotate).unwrap_err(),
            "You cannot annotate alice's project: it is shared with you for viewing."
        );
        assert_eq!(
            outsider(Some(ReadAnnotate))
                .check_annotation(Some("alice"))
                .unwrap_err(),
            "This annotation belongs to alice; you can edit only your own."
        );
    }
}
