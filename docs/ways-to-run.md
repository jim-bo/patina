# Ways to run Patina

Most people need only the app. A server is for sharing: accounts, projects a
group works on together, and slides opened in a browser. This page helps you
choose; each guide has the steps.

| You want to | Use | Guide |
| --- | --- | --- |
| Look at public slides and scans, with nothing to install | patina.bio | [Open it](https://patina.bio) |
| Work on your own slides and scans | The app on your computer | [Install](install.md) |
| Share projects in a lab or a hospital | A server on your own hardware | [Patina on your own hardware](on-premise.md) |
| See what a Patina server is like, then delete it | A server on Google Cloud | [Trying a server on Google Cloud](google-cloud.md) |
| Let anyone sign in and work on public slides | A public server | [Running a public server](deploy.md) |
| Show chosen public slides to anyone, with no sign-in | A view-only site | [A view-only site](view-only.md) |

**For patient data**, use only the app or a server on your own hardware, and
only where your institution allows it.

## Side by side

| | The app | Your own hardware | Google Cloud | Public server | View-only site |
| --- | --- | --- | --- | --- | --- |
| **You need** | A Mac or a Linux PC | A Linux server with Docker | A Google Cloud project with billing on | A small Linux VM, a domain, and Cloudflare and Auth0 accounts | A domain, and a Cloudflare account |
| **Setting up** | A download | One script, then `docker compose up` | One command, about seven minutes | Five steps by hand, on three websites and the VM | Several steps, with GitHub Actions |
| **Cost** | Free | Your hardware | A few dollars a month unused, more when busy | The VM; the rest fits free plans | Cloudflare's, by use; making new tiles needs its paid plan |
| **Signing in** | None | Your Keycloak or another OIDC provider, or passwords | One login the script makes | Social accounts through Auth0, or as a guest | None |
| **Slides** | Files on your computer, or public ones | Your folders or buckets | A private bucket, or public ones | Public datasets only | Public datasets only |
| **Records are kept in** | Files on your computer | Files, or PostgreSQL | Firestore | Files on the VM | Nothing to keep: visitors change nothing |
| **Patient data** | Yes, on a computer approved for it | Yes, after [these steps](on-premise.md#before-patient-data-goes-in) | **No** | **No** | **No** |

Patina is in early development and for research use only, whichever way you run
it. A setting such as [PHI mode](phi-mode.md) helps protect patient data, but
does not make a server HIPAA compliant: that is up to the institution.

## The app on your computer

The app does the most, and never needs a server. Your slides, projects and
annotations stay on your computer. Releases are for macOS and Linux; on Windows,
build it from source.

It can also run a small server just for you, so that your AI agents
reach the same projects. The app [starts it
itself](server.md#started-by-the-desktop-app). It listens on your computer only.

## Your own hardware

This is the version for a lab or a hospital. It runs inside your network and
needs no cloud, and it can work with no internet at all. People open Patina in a
browser, or sign in to the server from the app.

**How well tested.** An automatic test sets one up, from the first command to
restoring a backup, with Keycloak and PostgreSQL in containers. No site's own
Keycloak has been tried yet, and PostgreSQL is new. One server runs at a time,
and cell detection uses the processor, not a GPU.

Without Docker, the [server program](server.md#run-it) runs by itself on Linux.
You then set up certificates, restarts and backups yourself.

## Google Cloud

This is an example that you can start, look at and delete with one command each.
It comes with a login and three public slides. It runs on Cloud Run, which stops
the server when nobody uses it, and keeps its records in Firestore.

**How well tested.** The script has set up a server on Google Cloud once, and deleted
it again with nothing left behind. Servers like it passed trials there, as one copy
and as three. The cost of an unused one is an estimate. Not tried yet: starting it
from Cloud Shell, switching on Google's services in a new project, and the option of
signing in with Google accounts.

## A site for the public

There are two kinds, and both show public datasets only.

- **A view-only site** has no accounts and no server to look after: visitors look,
  and change nothing. [patina.bio](https://patina.bio) runs this way.
- **A public server** lets people sign in, or try it as a guest, and keep projects
  and annotations.

**How well tested.** patina.bio is live as a view-only site. The public server's
recipe has not been run from start to finish, and has [a known problem with
guest limits](https://github.com/jim-bo/patina/issues/521).

## Moving between them

- **From the app to a server:** choose **Sign in to a server…** on Home. The
  server's projects then open beside your own.
- **Annotations** go from one place to another as GeoJSON, which QuPath reads too.
- **A server's records** stay in the kind of storage it started with. Nothing
  moves them between files, PostgreSQL and Firestore yet.
