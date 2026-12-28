# Archived: hosting on Google Cloud in stages

**Replaced on 2026-12-23** by the serverless design in
[Google Cloud](../../google-cloud.md). Written 2026-12-17.

## The idea

Three stages: a virtual machine, then Cloud Run with a Cloud SQL database, then a
cloud server with a helper in each hospital that reads slides where they are.

## Why it was replaced

It kept a database running all the time. The later design keeps nothing running
when nobody uses it, with records in Firestore. For a server used all day, or
inside one institution, [On premise](../../on-premise.md) is the answer.

## What was kept

Combining an institution's own server with a cloud is still open. It is in
[On premise, combining them](../../on-premise.md#later-combining-them).
