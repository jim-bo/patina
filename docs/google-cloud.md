# A server on Google Cloud

`scripts/gcp-server.mjs` sets up a Patina server in a Google Cloud project of
yours. People sign in with their Google accounts. The server runs on Cloud Run,
which starts copies of it when people come and stops them when they leave, and
keeps its records in Firestore and its files in a private bucket.

**It is new.** The parts passed [trials on Google Cloud](https://github.com/jim-bo/patina/blob/main/planning/google-cloud.md),
but nobody has set up a server with this script and signed in to it yet. Do not
keep patient data in it.

## What you need

- A Google Cloud project with billing on, best one of its own: the server may
  read every Firestore database in its project.
- Someone who owns the project, for the setup.
- A few dollars a month. The script says what the most is that its machines
  could cost. Set a [budget alert](https://cloud.google.com/billing/docs/how-to/budgets).

## Setting it up

Do this in [Cloud Shell](https://shell.cloud.google.com), where you are signed in
already, or anywhere with `gcloud` and Node.js 22:

```sh
git clone https://github.com/jim-bo/patina && cd patina
node scripts/gcp-server.mjs                                        # what it would do and cost
node scripts/gcp-server.mjs --address --login --project MY-PROJECT # the server's address
```

**1. The Google sign-in.** In the console, under
[Google Auth Platform](https://console.cloud.google.com/auth/clients), make a
client of the type *Web application*. Its *authorized redirect URI* is the
address to come back to that `--address` printed. For people of one Workspace
only, choose *Internal* as the audience. Copy the client's id and secret.

**2. Who may come in.** Write a settings file outside the repository:

```json
{
  "client_id": "1234-abc.apps.googleusercontent.com",
  "domain": "example.org",
  "admins": ["jo@example.org"]
}
```

| Setting | What |
| --- | --- |
| `domain` | Everyone in this Google Workspace, going by the account and not by its address |
| `allowed_emails` | Instead of `domain`: single people, by their whole addresses |
| `admins` | Who runs the server. They have to be let in by the line above, too |
| `address` | The server's address, if it is not Cloud Run's own. Point the domain at the service [as Google describes](https://docs.cloud.google.com/run/docs/mapping-custom-domains) |
| `help` | What someone who is not in `allowed_emails` is told |

**3. Start it.** This costs money from here on:

```sh
read -rs PATINA_OIDC_SECRET && export PATINA_OIDC_SECRET           # paste the client's secret
node scripts/gcp-server.mjs --run --login --project MY-PROJECT --settings ~/patina.json
```

The first time takes about ten minutes. Run the same line again after a change
of the settings, or for a newer version of the server; the secret is only needed
the first time.

## Using it

- Everyone who signs in is in the group *everyone*, whose members see and
  annotate each other's projects in it. Administrators make other groups.
- **Slides** go into the bucket and are then added by their path:

  ```sh
  gcloud storage cp SLIDE.svs gs://MY-PROJECT-patina-server/shared/slides/
  ```

  is `/shared/slides/SLIDE.svs` on the server. Public slides open by their
  address, as anywhere.
- **Scans** go in [over DICOMweb](dicom-server.md), at most 32 MB in one request.
- `--stop` takes the server away and keeps what is in it. `--run` brings it back.

## What it makes

Everything is under the name `patina-server` (`--name` gives another):

| What | For |
| --- | --- |
| Cloud Run service | The server, 3 copies at most (`--copies`) |
| Firestore database | The records. Protected from being deleted by accident |
| Bucket `PROJECT-patina-server` | Large pieces, scans, models, slides and de-identified copies. Private |
| Two secrets | The settings and the Google client's secret |
| Service account | What the server may do: its records, this bucket and these secrets |
| Artifact Registry repository | Passes on the server's published image |
