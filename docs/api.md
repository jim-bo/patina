# Server API reference

The Patina server describes its HTTP API as an
[OpenAPI 3.1](https://spec.openapis.org/oas/v3.1.0) document. Every server
serves it, and shows it as a page you can read and try requests from:

| Address | What it is |
| --- | --- |
| `/api/docs` | The API reference page |
| `/api/v1/openapi.json` | The OpenAPI document, for code generators and tools |

Both are public: the document says what the API can do, not what is in it.
The reference page needs nothing from the internet (the server carries its
own copy of [Scalar](https://github.com/scalar/scalar), MIT-licensed), so it
works on a server with no outside access.

The document for the current version is also in the repository, and on this
site as [openapi.json](openapi.json). To print the one for the server you
have installed:

```sh
patina-server openapi > openapi.json
```

## Signing in

Most endpoints need you to be signed in. There are two ways:

- **A token.** `POST /api/v1/auth/login` with `{"login": ..., "password": ...}`
  returns a token; send it as `Authorization: Bearer <token>`. Single sign-on
  gives you the same kind of token (see [Single sign-on](sign-in.md)).
- **A session cookie.** This is what the browser uses
  (`POST /api/v1/auth/session`). With the cookie, any request that changes
  something must also send the `x-patina-csrf` header.

The DICOMweb addresses also take the token as a Basic password, for programs
such as 3D Slicer ([DICOM server](dicom-server.md)).

On the reference page, choose **token** under Authentication and paste a
token to try requests.

## Errors

Every error is JSON with a stable code and a sentence:

```json
{ "error": "forbidden", "message": "you can't edit this project" }
```

The codes are `bad_request`, `unauthorized`, `forbidden`, `not_found`,
`conflict` (with `expected` and `actual` revisions), `unsupported`,
`rate_limited` (with `retry_after` seconds), `terms_required` (the server has
[terms of use](site.md#terms-of-use) the caller has not accepted yet) and
`internal`.

## What it covers

Every route under `/api/v1` is described: the server, signing in, your home
page and work list, users, groups, projects, slides, slide images (info,
tiles, associated images), annotations and detections, datasets, tags,
key-values, PHI status and checks, the PHI review queue, review workflows,
reader studies, analysis jobs and the audit log.

Single sign-on routes (`/api/v1/auth/oidc/...`, `/api/v1/auth/token`,
`/api/v1/auth/device`) are browser redirects and OAuth endpoints for the apps;
[Single sign-on](sign-in.md) describes them. Remote MCP (`POST /mcp`) is
described in [Driving Patina from an AI agent](mcp.md).

Some replies (review queues, workflows, studies) are described as plain JSON
objects for now; their fields are listed in the pages for those features.

## For developers

The handlers carry `#[utoipa::path]` attributes
([utoipa](https://github.com/juhaku/utoipa)), and
`crates/patina-server/src/openapi.rs` gathers them. The checked-in copy,
`docs/openapi.json`, must match what the code produces; a test fails when it
does not. After changing an endpoint, regenerate it with:

```sh
PATINA_UPDATE_DOCS=1 cargo test -p patina-server --test all openapi::
```

Another test calls every documented path on a running server, so a typo in a
path fails the build.
