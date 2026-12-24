# On premise, and together with a cloud

**Goal:** Patina runs entirely inside an institution's network, and the same
parts can be split between the institution and Google Cloud.

**Status, 2026-12-24:** one site runs with Docker Compose
([guide](../docs/on-premise.md)). A server on site reading slides from a bucket
works too, tested with a stand-in for the cloud. The rest of this page is a
proposal and nothing in it is agreed.

## Same parts, different places

There is one image. What differs is where each part runs and which settings it
gets, so the on-premise version and the cloud version are not two products.

| Part | On site | On Google Cloud |
| --- | --- | --- |
| Accounts, projects, annotations | SQLite on a local disk | Firestore ([next step there](google-cloud.md#the-database)) |
| Slides | Folders, or a bucket on site | A bucket |
| Tiles people have looked at | The server's disk | A bucket |
| Jobs | Workers, Slurm | Cloud Run ([paused](https://github.com/jim-bo/patina/issues/282)) |

## Three ways to combine them

The question that decides everything is **where the records live**: accounts,
projects and annotations have one home, and only one.

| | A. Home on site, cloud helps | B. Two homes, copies go across | C. Home in the cloud, site helps |
| --- | --- | --- | --- |
| Who it is for | A hospital that keeps patient data in the building | A hospital that shares de-identified data with others | A group already working in the cloud, with some slides on site |
| Records | On site | Each has its own | In the cloud |
| Slides | On site, and in buckets | Originals on site, de-identified copies in the cloud | In the cloud, and on site |
| If the link is down | Slides on site still work | Both still work | Nobody can sign in |
| Works today | Slides in buckets, with a cache on site | Each half alone, and making de-identified copies on site | Jobs on site, for slides the cloud server can also read |
| Missing | Jobs in the cloud | Sending the copies and their project across | A site node that shows its own slides |
| Needs Firestore | No | No (a cloud server on one machine will do) to start | Yes, to be more than one machine |

**Proposal: A first, then B, then C.** A is closest to working, does not wait
for Firestore, and leaves patient data where it is. B is how data usually leaves
a hospital: checked, de-identified and copied once, on purpose. C needs the most
new code and puts names and records in the cloud from the first day.

## Rules for any of them

- **Connections go outwards from the site.** The institution opens no port to
  the internet.
- **Work goes to the data.** A job runs where its slides may be read. If no
  place is allowed, it is refused, and nothing is moved. This is built:
  `[[jobs.compute]]` in [compute.md](../docs/compute.md#several-compute-targets).
- **Only de-identified slides leave,** and only when a person sends them.
- **The access log is kept at the home of the records.**

## What A still needs

1. **Try a real Google bucket.** Patina reads any bucket with the S3 API, and
   Google offers that with a special kind of key. It has not been tried. Signing
   in without a stored key would come later.
2. **Jobs in the cloud for a server on site.** A cloud job reports to the
   server, which is inside the building. Two ways: a private link between the
   two networks (VPN or Interconnect), or a small program on site that starts
   the cloud job and collects its results from the bucket. The second needs no
   way in, so it is the proposal. It belongs with the
   [Cloud Run launcher](https://github.com/jim-bo/patina/issues/282).
3. **A GPU image**, for workers on site as well as in the cloud.

## What B and C still need

- **B:** a "send to" step that puts de-identified copies in a bucket and makes
  the matching project on the other server. Annotations go with it once; keeping
  two servers in step is not proposed.
- **C:** a site node that draws its own slides for people on site, checks each
  request with the main server and reports what was looked at. Its cache is
  described under [an on-premise server](google-cloud.md#an-on-premise-server).

## Steps

| Step | Status |
| --- | --- |
| 1. One site with Docker Compose, tested from set-up to restore | Done |
| 2. A server on site reading a bucket, with a cache on its disk | Works against a test bucket; try a real one |
| 3. Agree the order A, B, C | Waiting for the owner |
| 4. Cloud jobs for a server on site | Not started, after 3 |
| 5. Send de-identified copies to a cloud server | Not started, after 3 |
| 6. A site node for a cloud server | Not started, after Firestore |
