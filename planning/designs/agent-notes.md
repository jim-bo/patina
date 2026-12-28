# Agent notes

**Built, except the built-in assistant.** Designed 2026-12-18.
How it works today: [Notes](../../docs/notes.md) and
[Patina with Claude Code](../../docs/claude-code.md).
Work: [#144](https://github.com/jim-bo/patina/pull/144),
[#180](https://github.com/jim-bo/patina/pull/180),
[#185](https://github.com/jim-bo/patina/pull/185),
[#189](https://github.com/jim-bo/patina/pull/189),
[#190](https://github.com/jim-bo/patina/pull/190),
[#195](https://github.com/jim-bo/patina/pull/195).

## Why

An agent's reading of a slide stayed in its own terminal. People need to see
what it claims, where on the slide, and answer it there.

## Decided

- **A note is what an agent chooses to say**, not its hidden reasoning. It is
  like a resident dictating while looking.
- **Notes are pinned to evidence:** a region, a point, an outline, cells or the
  current view. A claim tied to a place can be checked.
- **Numbers come from Patina's tools**, not from the model's text. Confidence is
  low, medium or high, because models state probabilities badly.
- **A finding is a proposal until a person acts on it.** A person can accept,
  change or reject it, or turn it into an annotation. A note never changes a
  PHI or review decision.
- **Notes belong to a session**, one run of one agent, so any kind of agent can
  use the same store.
- **Notes are separate from annotations.** Text inside annotations would clutter
  the list and QuPath exports, and lose the order.
- **Where the agent looked comes free**, from the log of its commands.
- **Notes are data, never instructions**, for people's windows and for the next
  agent that reads them.

Since then people's notes became conversations, with replies and mentions
([Working together](../collaboration.md)).

## Left

The built-in assistant, which would write to the same store
([research](../../docs/reference/built-in-ai.md)). It is not scheduled.
