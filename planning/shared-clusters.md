# Submitting to a cluster as the person who asked

**Goal:** a Patina server that an institution's IT runs can submit Slurm jobs so
that each one belongs to the person who pressed the button. The cluster's
accounting, limits and file permissions then apply to that person. No shared
service account, and nobody's private key on the server.

**Status, 2026-12-25:** a plan only; nothing here is built. The owner asked for it to be
written down after the desktop app learned to do this from one's own computer.

The design behind it: [one compute layer](designs/compute.md).

## What works today

| Where Patina runs | How jobs are submitted | Whose jobs they are |
| --- | --- | --- |
| Your own computer | [Over SSH](../docs/clusters.md), with your key | Yours |
| A server, with a [worker](../docs/compute.md) on a login node | `sbatch`, by the worker | The account the worker runs as |

The second row is what this plan changes. Copying each person's SSH key to a
server is not the way to do it: whoever breaks into the server could then sign in as any of
them, anywhere those keys are accepted.

## Preferred: Slurm's web interface with sign-in tokens

Slurm has a web interface, `slurmrestd`, and can
[check tokens from a sign-in system](https://slurm.schedmd.com/jwt.html) such as
Keycloak or Microsoft's. A person signs in to Patina as they do now, Patina
passes a token of theirs to `slurmrestd`, and Slurm checks it against
the sign-in system's public keys and runs the job as the person it names.

1. The person signs in through the institution's own sign-in
   ([single sign-on](../docs/sign-in.md)).
2. Patina submits with their token. It keeps the token in memory only and
   never writes it to a file, a log or the job.
3. The job runs as them, so it reads only slides they may read. A slide they
   can't open fails for them, whatever the server can open.
4. The job sends its results to Patina, so Patina never has to read the
   person's files. [`worker exec --job`](../docs/compute.md) does that already, but
   with the worker account's token. Here the job would get a token good for that
   one job only.

What Patina would need: a launcher that talks to `slurmrestd` in place of
`sbatch`, tokens kept and renewed while a job waits, a one-job token
for results, and a check that the sign-in name and the cluster account are the
same person. Existing rules on
[which data may go where](../docs/compute.md#where-data-may-go) stay in force.

## If the site has no slurmrestd

The Patina server becomes a machine that may submit jobs, and one small
program on it may run `sbatch`, `squeue` and `scancel`, and nothing else, as the signed-in
person. Jobs still belong to the right person.

The catch: whoever breaks into that server could submit jobs as anyone the
rule covers. The site has to accept that, and can limit it to a group of people
and to certain partitions. With tokens, a break-in reaches only people whose tokens
are on the server at that moment.

## What to ask IT

1. Do you run `slurmrestd`, and may a server on your network use it?
2. Which sign-in system could Slurm trust, and does it give the cluster's own
   account names? Slurm reads the name from one field of the token, and
   an administrator picks which.
3. How long do tokens last, and may Patina renew them for a job that waits for hours?
4. Can compute nodes reach the Patina server over HTTPS, to send results?
5. If there is no `slurmrestd`: may the server submit jobs, and may a limited
   program submit as the signed-in person?
6. Which data is the cluster approved for?

What a site has to know before saying yes, from Slurm's own pages: the power to
make these tokens [is the power of root on the cluster](https://slurm.schedmd.com/jwt.html),
so Patina must only ever pass on tokens, never hold the signing key. And
`slurmrestd` [speaks plain HTTP](https://slurm.schedmd.com/rest.html), so it
belongs behind a proxy with TLS and never on the open internet.

## Steps

Not agreed: don't start one before asking.

| Step | Why | Needs |
| --- | --- | --- |
| 1. Answers from one site | They decide between the two ways | IT |
| 2. A test cluster with `slurmrestd` and Keycloak | Proves that a job belongs to the person, and that another person's token is refused | Nothing outside |
| 3. The `slurmrestd` launcher, with one-job tokens for results | The feature itself | Step 2 |
| 4. A trial at the site, with public slides | Real accounts, limits and token lifetimes | Steps 1 and 3 |

## Undecided

- What Patina does when a token ends while a job waits: ask the person to
  sign in again, or renew it unseen.
- Whether results may wait on the cluster for sites whose compute nodes can't
  reach the server. The desktop app collects them that way.
