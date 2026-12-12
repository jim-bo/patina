# OMERO: users, groups and permissions

OMERO's group permission levels are the part of OMERO the Patina server
explicitly copies (decided December 2026): accounts, groups, and the four
levels private, read-only, read-annotate and read-write. This page records
how OMERO defines them so Patina's P5 behaves the way OMERO users expect.

![Group switcher in OMERO.web listing groups and their members](https://raw.githubusercontent.com/ome/omero-guide-introduction/master/docs/images/management1.png)

*Switching group and member in OMERO.web. Source: [OMERO guide, Data management](https://omero-guides.readthedocs.io/en/latest/introduction/docs/data-management.html), © OME, BSD licence; linked, not copied.*

Sources: [Groups and permissions system](https://omero.readthedocs.io/en/stable/sysadmins/server-permissions.html),
[Restricted administrators](https://omero.readthedocs.io/en/stable/sysadmins/restricted-admins.html),
[LDAP authentication](https://omero.readthedocs.io/en/stable/sysadmins/server-ldap.html),
[Publishing data](https://omero.readthedocs.io/en/stable/sysadmins/public.html),
[Managing groups and users guide](https://omero-guides.readthedocs.io/en/latest/introduction/docs/group-user-management.html).

## Roles

| Role | What they can do | Patina |
| --- | --- | --- |
| Administrator | Creates users and groups, sets group levels, acts on all data. | **Later (P5)** |
| Restricted administrator | Admin with a chosen subset of privileges (for example import for others, edit, delete, change ownership, manage users). Meant for facility managers and analysts. Added in OMERO 5.4. | **Later (P5)**, simplified: a few named privileges rather than many checkboxes |
| Group owner | Adds members to their group; can view, edit and delete members' data at every level, and annotate it except in private groups. Often the PI. | **Later (P5)** |
| Group member | Normal user. Full control of their own data. | **Later (P5)** |

Every user can do everything to their own data: create containers, import,
delete, rename, change display settings, annotate, draw ROIs, run scripts,
and move data to another group they belong to. Changing ownership is
reserved for admins.

## Group permission levels

A user logs in under one *current group*; new data goes into it. Data can be
shared at most with members of the same group.

| Level | Members see others' data | Members annotate others' data | Members edit/delete others' data | Typical use |
| --- | --- | --- | --- | --- |
| Private | No | No | No | Personal storage; PI checks a student's data |
| Read-only | Yes | No | No | Sharing finished data; publication |
| Read-annotate | Yes | Yes: tags, comments, ratings, attachments and saved ROIs on others' images | No (cannot remove others' annotations either) | Collaborative scoring and review |
| Read-write | Yes | Yes | Yes, including delete and removing annotations; not moving to another group or changing owner | Fully trusted teams |

Group owners and admins get more. Owners can view, edit and delete members'
data at every level, and annotate it at every level except private. Admins
(and restricted admins with the right privilege) can also move data between
groups and change ownership. In read-only and private groups, a member can
still draw ROIs on someone else's image to measure, but cannot save them.

How users use it: an admin creates the group with a level; owners add
members; members switch groups with a menu in the web client header.
Changing a level later is allowed with limits: only admins can promote to
read-write, and downgrading drops annotations that the new level would not
allow.

**Patina:** **Later (P5).** Keep the same four names and semantics, since
users of both tools will compare them. The plan's P5 gate tests exactly
the read-annotate rule (see each other's slides, annotate them, but not edit
each other's annotations). Two simplifications to consider:

- Make the "annotations on others' slides" rule apply to Patina
  annotations and classes, with explicit "owner" and "editors" fields so
  review workflows (pathologist corrects a trainee) can be granted without
  read-write.
- Do not allow downgrading a group that would silently drop data; require
  moving the data first.

## Moving data between groups and changing owner

- **What it is:** `chgrp` moves a project, dataset or image (with its
  annotations) to another group the user belongs to; `chown` changes owner
  (admins). Both handle linked objects and refuse moves that would break
  links across groups.
- **Patina:** **Later (P5).** Needed for "move from my private group to the
  lab group" flows.

## Authentication

- **What it is:** Local passwords, LDAP (users created and placed in groups
  automatically from the directory), and community add-ons for
  single sign-on in the web client. Sessions with timeouts; sudo-style
  "act as" for admins.
- **Patina:** **Later (P5)**: accounts plus OIDC first (hospitals have SSO),
  LDAP only on request.

## Public data and sharing

- **What it is:** A configured *public user* lets anonymous visitors browse a
  chosen read-only group in OMERO.web, open images in the viewer, or embed a
  viewer in another web page. Publications often use this. (Older "shares"
  for ad hoc sharing outside groups exist in the model but are little used.)
- **Patina:** **Later (P5+).** A read-only public link for a dataset is a
  likely request; design URLs so it can be added.

## Audit and history

- **What it is:** Every change creates an *event* with user, group, time and
  type; admins can query the event log.
- **Patina:** **Later (P5)**, already planned as an audit log. Annotation
  revisions (P2) make per-object history possible on desktop too.
