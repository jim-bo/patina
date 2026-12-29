# Trying a server on Google Cloud

One line starts a Patina server in a Google Cloud project of yours, with a login
for you and three public slides to look at. Another line deletes it again.

It runs on Cloud Run, which starts the server when someone comes and stops it
when they leave, and keeps its records in Firestore and its files in a private
bucket. It is an example of how to run Patina there: **do not keep patient data in
it**. [Ways to run Patina](ways-to-run.md) has the others, such as [your own
hardware](on-premise.md).

## Start it

You need a Google Cloud project that you own, with billing on. Best is one made for
this: the server may read every Firestore database in its project.

Open [Cloud Shell](https://shell.cloud.google.com), where you are signed in
already, and choose the project:

```sh
gcloud config set project MY-PROJECT
git clone --depth 1 https://github.com/jim-bo/patina && cd patina
node scripts/gcp-server.mjs          # says what it would do and cost, and does nothing
node scripts/gcp-server.mjs --run    # does it, in about seven minutes
```

At the end it prints the server's address, the login `admin` and its password.
Anywhere else than in Cloud Shell you need `gcloud`, signed in, and Node.js 22.

**What it costs.** Unused, a few dollars a month at most. The script says what the
most is that its machine could cost if it were busy day and night. Set a
[budget alert](https://cloud.google.com/billing/docs/how-to/budgets).

## Delete it

```sh
node scripts/gcp-server.mjs --remove patina-server
```

deletes the server and **everything in it**, your projects and slides too. Google
keeps deleted files for another week by default. To only take the server away and keep
what is in it, use `--stop`; `--run` brings it back.

## Using it

- **Your own slides** go into the bucket and are then added by their path:

  ```sh
  gcloud storage cp SLIDE.svs gs://MY-PROJECT-patina-server/shared/slides/
  ```

  is `/shared/slides/SLIDE.svs` on the server. Public slides open by their
  address, as anywhere.
- **Scans** go in [over DICOMweb](dicom-server.md), at most 32 MB in one request.
- **A newer version**, or a change of the options: run the same line again.
- **A build of your own**, to try something that isn't released: `--bundle FOLDER`
  runs the `patina-server` (built for Linux, with `--features firestore`) and the
  `web/` in that folder in place of the published image.
- **More people at once:** `--copies 3` lets Cloud Run start up to three copies.

## What it makes

Everything is under the name `patina-server` (`--name` gives another):

| What | For |
| --- | --- |
| Cloud Run service | The server, one copy at most (`--copies`) |
| Firestore database | The records. Protected from being deleted by accident |
| Bucket `PROJECT-patina-server` | Large pieces, scans, models, slides and de-identified copies. Private |
| Two secrets | The settings, and the password or the Google client's secret |
| Service account | What the server may do: its records, this bucket and these secrets |
| Artifact Registry repository | Passes on the server's published image |

## Signing in with Google instead

For a group of people, the server can take their Google accounts in place of the one
login. Nobody has tried this with a real Google client yet. Choose it for a new
server, because the `admin` login ends with it.

1. `node scripts/gcp-server.mjs --address` prints the *address to come back to*. In
   the console, under [Google Auth Platform](https://console.cloud.google.com/auth/clients),
   make a client of the type *Web application* with it as the *authorized redirect
   URI*. For people of one Workspace only, choose *Internal* as the audience.
2. Write a settings file outside the repository:

   ```json
   {
     "client_id": "1234-abc.apps.googleusercontent.com",
     "domain": "example.org",
     "admins": ["jo@example.org"]
   }
   ```

   `domain` lets in everyone in that Google Workspace. For single people, give
   `"allowed_emails": ["jo@gmail.com"]` instead, and with `help` what others are
   told. `admins` run the server. `address` is the server's address if it is
   [a domain of yours](https://docs.cloud.google.com/run/docs/mapping-custom-domains).
3. Start it with them. The client's secret is only needed the first time:

   ```sh
   read -rs PATINA_OIDC_SECRET && export PATINA_OIDC_SECRET    # paste the client's secret
   node scripts/gcp-server.mjs --run --settings ~/patina.json
   ```
